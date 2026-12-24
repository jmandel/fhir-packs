//! The reader must authenticate each page against the mounted root. Never
//! infer absence from a hole. Interior rowid cells bound (left, right].
pub type Result<T> = std::result::Result<T, String>;
fn num<const N: usize>(p: &[u8], i: usize) -> Result<[u8; N]> {
    p.get(i..i + N)
        .ok_or("invalid cell offset")?
        .try_into()
        .map_err(|_| "short cell".into())
}
fn word(p: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(num(p, i)?))
}
fn short(p: &[u8], i: usize) -> Result<usize> {
    Ok(u16::from_be_bytes(num(p, i)?) as usize)
}
fn varint(p: &[u8], offset: &mut usize) -> Result<u64> {
    let mut n = 0;
    for i in 0..9 {
        let x = *p.get(*offset).ok_or("short varint")?;
        *offset += 1;
        if i == 8 {
            return Ok((n << 8) | x as u64);
        }
        n = n << 7 | (x & 127) as u64;
        if x < 128 {
            return Ok(n);
        }
    }
    Err("invalid varint".into())
}
pub fn prove(
    root: u32,
    rid: u32,
    size: usize,
    mut read: impl FnMut(u32) -> Result<Vec<u8>>,
) -> Result<()> {
    let key = rid as u64;
    let mut seen = std::collections::HashSet::new();
    let mut page = |id: u32, what: &str| -> Result<Vec<u8>> {
        if id == 0 || !seen.insert(id) {
            return Err(format!("invalid {what} link {id}"));
        }
        let p = read(id).map_err(|e| format!("{what} page {id}: {e}"))?;
        if p.len() != size {
            return Err(format!("short page {id}"));
        }
        Ok(p)
    };
    let (mut lo, mut hi, mut id) = (None, u64::MAX, root);
    'path: for _ in 0..64 {
        let p = page(id, "B-tree")?;
        let interior = match p.first() {
            Some(5) => true,
            Some(13) => false,
            _ => return Err(format!("wrong page type {id}")),
        };
        let start = if interior { 12 } else { 8 };
        for j in 0..short(&p, 3)? {
            let mut i = short(&p, start + 2 * j)?;
            let (child, len) = if interior {
                let c = word(&p, i)?;
                i += 4;
                (c, 0)
            } else {
                (
                    0,
                    usize::try_from(varint(&p, &mut i)?).map_err(|_| "length")?,
                )
            };
            let k = varint(&p, &mut i)?;
            if k > hi || lo.is_some_and(|l| l >= k) {
                return Err(format!("bad separator {k} on {id}"));
            }
            if key > k {
                lo = Some(k);
                continue;
            }
            if interior {
                id = child;
                hi = k;
                continue 'path;
            }
            if key != k {
                break;
            }
            // SQLite table leaf payload rule (pack format has zero reserved bytes).
            let min = (size - 12) * 32 / 255 - 23;
            let max = size - 35;
            if len <= max {
                if len > size.saturating_sub(i) {
                    return Err("truncated cell".into());
                }
                return Ok(());
            }
            let proposal = min + (len - min) % (size - 4);
            let local = if proposal <= max { proposal } else { min };
            let mut next = word(&p, i + local)?;
            for _ in 0..(len - local).div_ceil(size - 4) {
                next = word(&page(next, "overflow")?, 0)?;
            }
            if next != 0 {
                return Err("extra overflow page".into());
            }
            return Ok(());
        }
        if !interior {
            return Err(format!(
                "missing row {rid} on leaf {id} between {lo:?} and {hi}"
            ));
        }
        id = word(&p, 8)?;
    }
    Err("excessive B-tree depth".into())
}

// Index separators are themselves rows. Both adjacent children can contain
// the same first-column integer, so visit both on equality.
pub fn prove_prefix(
    root: u32,
    key: u32,
    size: usize,
    read: impl Fn(u32) -> Result<Vec<u8>>,
) -> Result<()> {
    let key = key as u64;
    let mut stack = vec![(root, 0, u64::MAX)];
    let mut seen = std::collections::HashSet::new();
    let mut page = |id| {
        if id == 0 || !seen.insert(id) {
            return Err(format!("invalid index link {id}"));
        }
        let p = read(id).map_err(|e| format!("page {id}: {e}"))?;
        if p.len() != size {
            return Err(format!("short page {id}"));
        }
        Ok(p)
    };
    while let Some((id, mut lo, hi)) = stack.pop() {
        let p = page(id)?;
        let branch = match p[0] {
            2 => true,
            10 => false,
            _ => return Err(format!("wrong index page type {id}")),
        };
        let start = if branch { 12 } else { 8 };
        for j in 0..short(&p, 3)? {
            let mut i = short(&p, start + 2 * j)?;
            let child = if branch {
                let c = word(&p, i)?;
                i += 4;
                c
            } else {
                0
            };
            let len = usize::try_from(varint(&p, &mut i)?).map_err(|_| "payload length")?;
            let mut cursor = i;
            let header = usize::try_from(varint(&p, &mut cursor)?).map_err(|_| "header length")?;
            let tag = varint(&p, &mut cursor)?;
            let n = match tag {
                1..=4 => tag as usize,
                5 => 6,
                6 => 8,
                8 | 9 => 0,
                _ => return Err("non-integer index".into()),
            };
            if header < cursor - i || header > size || header + n > len {
                return Err("bad index header".into());
            }
            let mut k = u64::from(tag == 9);
            for b in p.get(i + header..i + header + n).ok_or("short index key")? {
                k = k << 8 | *b as u64;
            }
            if k < lo || k > hi {
                return Err(format!("bad index separator on page {id}"));
            }
            if branch && lo <= key && key <= k {
                stack.push((child, lo, k))
            }
            lo = k;
            if key != k {
                continue;
            }
            let max = (size - 12) * 64 / 255 - 23;
            if len <= max {
                if len > size - i {
                    return Err("truncated index record".into());
                }
                continue;
            }
            let min = (size - 12) * 32 / 255 - 23;
            let proposal = min + (len - min) % (size - 4);
            let local = if proposal <= max { proposal } else { min };
            let mut next = word(&p, i + local)?;
            for _ in 0..(len - local).div_ceil(size - 4) {
                next = word(&page(next)?, 0)?;
            }
            if next != 0 {
                return Err("extra index overflow".into());
            }
        }
        if branch && lo <= key && key <= hi {
            stack.push((word(&p, 8)?, lo, hi))
        }
    }
    Ok(())
}
