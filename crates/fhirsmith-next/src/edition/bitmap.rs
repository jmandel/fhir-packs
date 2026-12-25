//! Borrowed portable Roaring reader. No bitmap materialisation or global heap
//! calls: visit the stored membership facts directly. Format follows CRoaring's
//! ra_portable_deserialize_size (also shipped in FHIRsmith's roaring dependency).
pub fn visit(data: &[u8], mut emit: impl FnMut(u32)) -> Result<(), &'static str> {
    ranges(data, |start, end| {
        for id in start..=end {
            emit(id)
        }
    })
}

fn u16at(b: &[u8], n: usize) -> Result<u16, &'static str> {
    let end = n.checked_add(2).ok_or("short roaring u16")?;
    Ok(u16::from_le_bytes(
        b.get(n..end)
            .ok_or("short roaring u16")?
            .try_into()
            .unwrap(),
    ))
}
fn u32at(b: &[u8], n: usize) -> Result<u32, &'static str> {
    let end = n.checked_add(4).ok_or("short roaring u32")?;
    Ok(u32::from_le_bytes(
        b.get(n..end)
            .ok_or("short roaring u32")?
            .try_into()
            .unwrap(),
    ))
}
fn directory(data: &[u8]) -> Result<(bool, usize, usize, usize), &'static str> {
    let cookie = u32at(data, 0)?;
    let run = cookie & 65535 == 12347;
    if !run && cookie != 12346 {
        return Err("invalid roaring cookie");
    }
    let n = if run {
        (cookie >> 16) as usize + 1
    } else {
        u32at(data, 4)? as usize
    };
    if n > 65536 {
        return Err("too many roaring containers");
    }
    let header = if run { 4 + n.div_ceil(8) } else { 8 };
    let payload = header + 4 * n + if !run || n >= 4 { 4 * n } else { 0 };
    if data.len() < payload {
        return Err("short roaring header");
    }
    Ok((run, n, header, payload))
}

/// Run containers remain intervals, allowing rank selection without emitting
/// every member of a large dense posting.
pub fn ranges(data: &[u8], mut emit: impl FnMut(u32, u32)) -> Result<(), &'static str> {
    try_ranges(
        data,
        |s| s,
        || Ok(()),
        |lo, hi| {
            emit(lo, hi);
            Ok(())
        },
    )
}

pub(crate) enum Chunk {
    Range(u32, u32),
    Word(u32, u64),
}

pub(crate) fn visit_chunks(data: &[u8], mut emit: impl FnMut(Chunk)) -> Result<(), &'static str> {
    try_chunks(
        data,
        |s| s,
        || Ok(()),
        |chunk| {
            emit(chunk);
            Ok(())
        },
    )
}

pub(crate) fn visit_chunks_bounded(
    data: &[u8],
    max_id: u32,
    mut emit: impl FnMut(Chunk),
) -> Result<(), &'static str> {
    if declared_cardinality(data)? > (max_id as usize).saturating_add(1) {
        return Err("roaring cardinality exceeds edition concept count");
    }
    try_chunks(
        data,
        |s| s,
        || Ok(()),
        |chunk| {
            let hi = match chunk {
                Chunk::Range(_, hi) => hi,
                Chunk::Word(base, word) => base | (63 - word.leading_zeros()),
            };
            if hi > max_id {
                return Err("roaring member exceeds edition concept count");
            }
            emit(chunk);
            Ok(())
        },
    )
}

pub(crate) fn checked_ranges_bounded(
    data: &[u8],
    max_id: u32,
    mut check: impl FnMut() -> Result<(), super::EditionError>,
    mut emit: impl FnMut(u32, u32),
) -> Result<(), super::EditionError> {
    if declared_cardinality(data).map_err(super::EditionError::storage)?
        > (max_id as usize).saturating_add(1)
    {
        return Err(super::EditionError::storage(
            "roaring cardinality exceeds edition concept count",
        ));
    }
    try_ranges(data, super::EditionError::storage, &mut check, |lo, hi| {
        if hi > max_id {
            return Err(super::EditionError::storage(
                "roaring member exceeds edition concept count",
            ));
        }
        emit(lo, hi);
        Ok(())
    })
}

pub(crate) fn declared_cardinality(data: &[u8]) -> Result<usize, &'static str> {
    let (_, n, header, _) = directory(data)?;
    let entries = data[header..header + n * 4].as_chunks::<4>().0;
    entries.iter().try_fold(0usize, |sum, row| {
        sum.checked_add(usize::from(u16::from_le_bytes([row[2], row[3]])) + 1)
            .ok_or("roaring cardinality overflow")
    })
}

pub(crate) fn checked_ranges(
    data: &[u8],
    mut check: impl FnMut() -> Result<(), super::EditionError>,
    mut emit: impl FnMut(u32, u32),
) -> Result<(), super::EditionError> {
    try_ranges(data, super::EditionError::storage, &mut check, |lo, hi| {
        emit(lo, hi);
        Ok(())
    })
}

/// A point-probe driver can stop immediately on cancellation or a downstream
/// error, including in the middle of a many-member run container.
pub(crate) fn try_visit(
    data: &[u8],
    mut visit: impl FnMut(u32) -> Result<(), String>,
) -> Result<(), String> {
    try_ranges(
        data,
        str::to_owned,
        || Ok(()),
        |lo, hi| (lo..=hi).try_for_each(&mut visit),
    )
}

pub(crate) fn try_visit_edition(
    data: &[u8],
    mut visit: impl FnMut(u32) -> Result<(), super::EditionError>,
) -> Result<(), super::EditionError> {
    try_ranges(
        data,
        super::EditionError::storage,
        || Ok(()),
        |lo, hi| (lo..=hi).try_for_each(&mut visit),
    )
}

fn try_ranges<E>(
    data: &[u8],
    corrupt: fn(&'static str) -> E,
    check: impl FnMut() -> Result<(), E>,
    mut emit: impl FnMut(u32, u32) -> Result<(), E>,
) -> Result<(), E> {
    try_chunks(data, corrupt, check, |chunk| match chunk {
        Chunk::Range(lo, hi) => emit(lo, hi),
        Chunk::Word(base, mut word) => {
            while word != 0 {
                let id = base | word.trailing_zeros();
                emit(id, id)?;
                word &= word - 1;
            }
            Ok(())
        }
    })
}

fn try_chunks<E>(
    data: &[u8],
    corrupt: fn(&'static str) -> E,
    mut check: impl FnMut() -> Result<(), E>,
    mut emit: impl FnMut(Chunk) -> Result<(), E>,
) -> Result<(), E> {
    let (run, n, header, mut at) = directory(data).map_err(corrupt)?;
    let mut last = None;
    for i in 0..n {
        check()?;
        let key = u16at(data, header + 4 * i).map_err(corrupt)? as u32;
        if last.is_some_and(|v| key <= v) {
            return Err(corrupt("unsorted roaring keys"));
        }
        last = Some(key);
        let card = u16at(data, header + 4 * i + 2).map_err(corrupt)? as usize + 1;
        let is_run = run && (data[4 + i / 8] & (1 << (i % 8))) != 0;
        if !run || n >= 4 {
            let off = u32at(data, header + 4 * n + 4 * i).map_err(corrupt)? as usize;
            if off != at {
                return Err(corrupt("invalid roaring offset"));
            }
        }
        let base = key << 16;
        let mut actual = 0;
        if is_run {
            let count = u16at(data, at).map_err(corrupt)? as usize;
            at += 2;
            let mut end_before = None;
            for _ in 0..count {
                let start = u16at(data, at).map_err(corrupt)? as u32;
                let end = start + u16at(data, at + 2).map_err(corrupt)? as u32;
                at += 4;
                if end > 65535 || end_before.is_some_and(|v| start <= v) {
                    return Err(corrupt("invalid roaring run"));
                }
                end_before = Some(end);
                emit(Chunk::Range(base | start, base | end))?;
                actual += (end - start + 1) as usize;
            }
        } else if card > 4096 {
            let end = at
                .checked_add(8192)
                .ok_or_else(|| corrupt("short roaring bitset"))?;
            let bits = data
                .get(at..end)
                .ok_or_else(|| corrupt("short roaring bitset"))?;
            for (j, bytes) in bits.as_chunks::<8>().0.iter().enumerate() {
                let word = u64::from_le_bytes(*bytes);
                if word != 0 {
                    emit(Chunk::Word(base | (j as u32 * 64), word))?;
                    actual += word.count_ones() as usize;
                }
            }
            at = end;
        } else {
            let mut prev = None;
            for _ in 0..card {
                let value = u16at(data, at).map_err(corrupt)? as u32;
                at += 2;
                if prev.is_some_and(|v| value <= v) {
                    return Err(corrupt("unsorted roaring array"));
                }
                prev = Some(value);
                emit(Chunk::Range(base | value, base | value))?;
                actual += 1;
            }
        }
        if actual != card {
            return Err(corrupt("roaring cardinality mismatch"));
        }
    }
    if at != data.len() {
        return Err(corrupt("trailing roaring bytes"));
    }
    Ok(())
}

/// The caller has verified this posting with `checked_ranges` before probing it.
/// Roaring omits offsets only for a run-encoded directory with fewer than four entries.
pub(crate) fn contains_validated(data: &[u8], id: u32) -> Result<bool, &'static str> {
    let (runs, n, header, mut at) = directory(data)?;
    let records = data[header..header + n * 4].as_chunks::<4>().0;
    let key = (id >> 16) as u16;
    let Ok(i) = records.binary_search_by_key(&key, |r| u16::from_le_bytes([r[0], r[1]])) else {
        return Ok(false);
    };
    let is_run = |j: usize| runs && data[4 + j / 8] & (1 << (j % 8)) != 0;
    let cardinality =
        |j: usize| usize::from(u16::from_le_bytes([records[j][2], records[j][3]])) + 1;
    if !runs || n >= 4 {
        at = u32at(data, header + n * 4 + i * 4)? as usize;
    } else {
        for j in 0..i {
            at += if is_run(j) {
                2 + 4 * usize::from(u16at(data, at)?)
            } else if cardinality(j) > 4096 {
                8192
            } else {
                2 * cardinality(j)
            };
        }
    }
    let low = id as u16;
    if is_run(i) {
        let count = usize::from(u16at(data, at)?);
        let run_start = at.checked_add(2).ok_or("short roaring run")?;
        let run_end = count
            .checked_mul(4)
            .and_then(|n| run_start.checked_add(n))
            .ok_or("short roaring run")?;
        let runs = data
            .get(run_start..run_end)
            .ok_or("short roaring run")?
            .as_chunks::<4>()
            .0;
        let end = runs.partition_point(|r| u16::from_le_bytes([r[0], r[1]]) <= low);
        Ok(end != 0 && {
            let r = runs[end - 1];
            low.checked_sub(u16::from_le_bytes([r[0], r[1]]))
                .is_some_and(|d| d <= u16::from_le_bytes([r[2], r[3]]))
        })
    } else if cardinality(i) > 4096 {
        let idx = at
            .checked_add(usize::from(low) / 8)
            .ok_or("short roaring bitset")?;
        let byte = data.get(idx).ok_or("short roaring bitset")?;
        Ok(byte & (1 << (low % 8)) != 0)
    } else {
        let end = at
            .checked_add(2 * cardinality(i))
            .ok_or("short roaring array")?;
        let array = data
            .get(at..end)
            .ok_or("short roaring array")?
            .as_chunks::<2>()
            .0;
        Ok(array
            .binary_search_by_key(&low, |v| u16::from_le_bytes(*v))
            .is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_ranges_reject_cancelled_and_inconsistent_postings() {
        // One run representing 0 through 4999.
        let mut data = 12347u32.to_le_bytes().to_vec();
        data.push(1);
        for v in [0u16, 4999, 1, 0, 4999] {
            data.extend(v.to_le_bytes());
        }
        assert_eq!(declared_cardinality(&data), Ok(5000));
        let mut visited = 0;
        let stopped = try_visit(&data, |_| {
            visited += 1;
            if visited == 3 {
                Err("cancelled".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(stopped, Err("cancelled".into()));
        assert_eq!(visited, 3);
        assert_eq!(
            checked_ranges(
                &data,
                || Err(super::super::EditionError::timeout()),
                |_, _| panic!()
            ),
            Err(super::super::EditionError::timeout())
        );
        data[7] = 0;
        assert_eq!(
            checked_ranges(&data, || Ok(()), |_, _| {}),
            Err(super::super::EditionError::storage(
                "roaring cardinality mismatch"
            ))
        );
        assert!(declared_cardinality(&data[..8]).is_err());
    }

    #[test]
    fn point_probes_agree_with_walk_for_all_portable_containers() {
        // Three containers: run, array, bitset, with no offset table.
        let mut data = ((2u32 << 16) | 12347).to_le_bytes().to_vec();
        data.push(1);
        for (key, cardinality_minus_one) in [(0u16, 3u16), (2, 2), (5, 4096)] {
            data.extend(key.to_le_bytes());
            data.extend(cardinality_minus_one.to_le_bytes());
        }
        for n in [2u16, 1, 2, 65535, 0, 0, 9, 65535] {
            data.extend(n.to_le_bytes());
        }
        let mut bits = vec![0u8; 8192];
        bits[..512].fill(255);
        bits[8191] = 128;
        data.extend(bits);
        let mut expected = vec![false; 6 * 65536];
        visit(&data, |id| expected[id as usize] = true).unwrap();
        for (id, want) in expected.into_iter().enumerate() {
            assert_eq!(contains_validated(&data, id as u32).unwrap(), want);
        }

        // Two array containers with the mandatory no-run offset table.
        let mut array = 12346u32.to_le_bytes().to_vec();
        array.extend(2u32.to_le_bytes());
        for n in [1u16, 0, 65535, 0] {
            array.extend(n.to_le_bytes());
        }
        for offset in [24u32, 26] {
            array.extend(offset.to_le_bytes());
        }
        for n in [5u16, 65535] {
            array.extend(n.to_le_bytes());
        }
        ranges(&array, |_, _| ()).unwrap();
        for (id, want) in [
            (0, false),
            (65541, true),
            (u32::MAX, true),
            (u32::MAX - 1, false),
        ] {
            assert_eq!(contains_validated(&array, id).unwrap(), want);
        }
        array.pop();
        assert!(ranges(&array, |_, _| ()).is_err());
    }
}
