//! Java's sort for lists of objects, comparison by comparison. That matters where an order is not consistent, and
//! where comparing can fail: which items are compared, and in which order, then decides the result.

use std::cmp::Ordering::{self, Less};

const SHORT: usize = 32;
const GALLOP: isize = 7;

/// What Java throws when it finds that an order contradicts itself, which it does not always.
const INCONSISTENT: &str = "Comparison method violates its general contract!";

/// Sorts a list. Java leaves it half sorted if a comparison fails; here it is left as it was.
pub fn sort<T: Clone, E: From<String>>(
    list: &mut Vec<T>,
    compare: &mut dyn FnMut(&T, &T) -> Result<Ordering, E>,
) -> Result<(), E> {
    let n = list.len();
    if n < 2 {
        return Ok(());
    }
    let mut s = Sorter { a: list.clone(), compare, runs: Vec::new(), gallop: GALLOP };
    if n < SHORT {
        let run = s.first_run(0, n)?;
        s.insert(0, n, run)?;
    } else {
        s.merge_runs()?;
    }
    *list = s.a;
    Ok(())
}

struct Sorter<'c, T, E> {
    a: Vec<T>,
    compare: &'c mut dyn FnMut(&T, &T) -> Result<Ordering, E>,
    /// Where each sorted part begins, and its length.
    runs: Vec<(usize, usize)>,
    gallop: isize,
}

/// The length from which parts are merged.
fn least_run(mut n: usize) -> usize {
    let mut rest = 0;
    while n >= SHORT {
        rest |= n & 1;
        n >>= 1;
    }
    n + rest
}

impl<T: Clone, E: From<String>> Sorter<'_, T, E> {
    fn is_less(&mut self, a: &T, b: &T) -> Result<bool, E> {
        Ok((self.compare)(a, b)? == Less)
    }

    /// The length of the part from `low` that is sorted, after reversing it if it descends.
    fn first_run(&mut self, low: usize, high: usize) -> Result<usize, E> {
        if low + 1 == high {
            return Ok(1);
        }
        let mut descends = false;
        let mut end = low + 1;
        while end < high {
            let less = (self.compare)(&self.a[end], &self.a[end - 1])? == Less;
            if end == low + 1 {
                descends = less;
            } else if less != descends {
                break;
            }
            end += 1;
        }
        if descends {
            self.a[low..end].reverse();
        }
        Ok(end - low)
    }

    /// Inserts each of the items after the first `sorted` ones where it belongs.
    fn insert(&mut self, low: usize, high: usize, sorted: usize) -> Result<(), E> {
        for i in low + sorted..high {
            let (mut left, mut right) = (low, i);
            while left < right {
                let middle = (left + right) / 2;
                if (self.compare)(&self.a[i], &self.a[middle])? == Less {
                    right = middle;
                } else {
                    left = middle + 1;
                }
            }
            self.a[left..=i].rotate_right(1);
        }
        Ok(())
    }

    fn merge_runs(&mut self) -> Result<(), E> {
        let n = self.a.len();
        let least = least_run(n);
        let mut low = 0;
        while low < n {
            let mut run = self.first_run(low, n)?;
            if run < least {
                let forced = least.min(n - low);
                self.insert(low, low + forced, run)?;
                run = forced;
            }
            self.runs.push((low, run));
            self.collapse()?;
            low += run;
        }
        while self.runs.len() > 1 {
            let mut i = self.runs.len() - 2;
            if i > 0 && self.runs[i - 1].1 < self.runs[i + 1].1 {
                i -= 1;
            }
            self.merge_at(i)?;
        }
        Ok(())
    }

    /// Merges until each part is longer than the two after it together.
    fn collapse(&mut self) -> Result<(), E> {
        while self.runs.len() > 1 {
            let mut i = self.runs.len() - 2;
            let len = |i: usize| self.runs[i].1;
            if (i > 0 && len(i - 1) <= len(i) + len(i + 1)) || (i > 1 && len(i - 2) <= len(i) + len(i - 1)) {
                if len(i - 1) < len(i + 1) {
                    i -= 1;
                }
            } else if len(i) > len(i + 1) {
                break;
            }
            self.merge_at(i)?;
        }
        Ok(())
    }

    fn merge_at(&mut self, i: usize) -> Result<(), E> {
        let ((mut base1, mut len1), (base2, len2)) = (self.runs[i], self.runs[i + 1]);
        self.runs[i].1 = len1 + len2;
        self.runs.remove(i + 1);
        // What is already in its place at either end.
        let first = self.a[base2].clone();
        let skipped = self.gallop_right(&first, None, base1, len1, 0)?;
        base1 += skipped;
        len1 -= skipped;
        if len1 == 0 {
            return Ok(());
        }
        let last = self.a[base1 + len1 - 1].clone();
        let len2 = self.gallop_left(&last, None, base2, len2, len2 - 1)?;
        match len2 {
            0 => Ok(()),
            _ if len1 <= len2 => self.merge_low(base1, len1, base2, len2),
            _ => self.merge_high(base1, len1, base2, len2),
        }
    }

    /// Where `key` belongs among sorted items, before those that are equal to it. `other` stands in for the list.
    fn gallop_left(&mut self, key: &T, other: Option<&[T]>, base: usize, len: usize, hint: usize) -> Result<usize, E> {
        self.search(key, other, base, len, hint, |order| order == Ordering::Greater)
    }

    /// The same, after those that are equal to it.
    fn gallop_right(&mut self, key: &T, other: Option<&[T]>, base: usize, len: usize, hint: usize) -> Result<usize, E> {
        self.search(key, other, base, len, hint, |order| order != Less)
    }

    /// The first item that `is_before` does not hold for: first in growing steps from `hint`, then by halves.
    fn search(
        &mut self,
        key: &T,
        other: Option<&[T]>,
        base: usize,
        len: usize,
        hint: usize,
        is_before: fn(Ordering) -> bool,
    ) -> Result<usize, E> {
        let mut is_after = |i: usize| -> Result<bool, E> {
            Ok(is_before((self.compare)(key, &other.unwrap_or(&self.a)[base + i])?))
        };
        let (mut last, mut step) = (0, 1);
        let (mut low, mut high);
        if is_after(hint)? {
            let most = len - hint;
            while step < most && is_after(hint + step)? {
                last = step;
                step = step * 2 + 1;
            }
            (low, high) = (hint + last + 1, hint + step.min(most));
        } else {
            let most = hint + 1;
            while step < most && !is_after(hint - step)? {
                last = step;
                step = step * 2 + 1;
            }
            (low, high) = (hint + 1 - step.min(most), hint - last);
        }
        while low < high {
            let middle = low + (high - low) / 2;
            if is_after(middle)? {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        Ok(high)
    }

    fn copy(&mut self, from: usize, to: usize, len: usize) {
        for i in 0..len {
            // Both ranges can overlap.
            let i = if from < to { len - 1 - i } else { i };
            self.a[to + i] = self.a[from + i].clone();
        }
    }

    /// Merges two neighbours from their beginnings, with a copy of the first, which is not longer.
    fn merge_low(&mut self, base1: usize, mut len1: usize, base2: usize, mut len2: usize) -> Result<(), E> {
        let own: Vec<T> = self.a[base1..base1 + len1].to_vec();
        let (mut one, mut two, mut to) = (0, base2, base1);
        self.a[to] = self.a[two].clone();
        (to, two, len2) = (to + 1, two + 1, len2 - 1);
        let mut least = self.gallop;
        'all: {
            if len2 == 0 || len1 == 1 {
                break 'all;
            }
            loop {
                let (mut wins1, mut wins2) = (0isize, 0isize);
                while (wins1 | wins2) < least {
                    let second = self.a[two].clone();
                    if self.is_less(&second, &own[one])? {
                        self.a[to] = second;
                        (to, two, len2) = (to + 1, two + 1, len2 - 1);
                        (wins1, wins2) = (0, wins2 + 1);
                        if len2 == 0 {
                            break 'all;
                        }
                    } else {
                        self.a[to] = own[one].clone();
                        (to, one, len1) = (to + 1, one + 1, len1 - 1);
                        (wins1, wins2) = (wins1 + 1, 0);
                        if len1 == 1 {
                            break 'all;
                        }
                    }
                }
                loop {
                    let second = self.a[two].clone();
                    let count1 = self.gallop_right(&second, Some(&own), one, len1, 0)?;
                    if count1 != 0 {
                        self.a[to..to + count1].clone_from_slice(&own[one..one + count1]);
                        (to, one, len1) = (to + count1, one + count1, len1 - count1);
                        if len1 <= 1 {
                            break 'all;
                        }
                    }
                    self.a[to] = second;
                    (to, two, len2) = (to + 1, two + 1, len2 - 1);
                    if len2 == 0 {
                        break 'all;
                    }
                    let count2 = self.gallop_left(&own[one], None, two, len2, 0)?;
                    if count2 != 0 {
                        self.copy(two, to, count2);
                        (to, two, len2) = (to + count2, two + count2, len2 - count2);
                        if len2 == 0 {
                            break 'all;
                        }
                    }
                    self.a[to] = own[one].clone();
                    (to, one, len1) = (to + 1, one + 1, len1 - 1);
                    if len1 == 1 {
                        break 'all;
                    }
                    least -= 1;
                    if (count1 as isize) < GALLOP && (count2 as isize) < GALLOP {
                        break;
                    }
                }
                least = least.max(0) + 2;
            }
        }
        self.gallop = least.max(1);
        match len1 {
            0 => return Err(INCONSISTENT.to_string().into()),
            1 if len2 > 0 => {
                self.copy(two, to, len2);
                self.a[to + len2] = own[one].clone();
            }
            _ => self.a[to..to + len1].clone_from_slice(&own[one..one + len1]),
        }
        Ok(())
    }

    /// The same from their ends, with a copy of the second, which is shorter. Positions are those after an item.
    fn merge_high(&mut self, base1: usize, mut len1: usize, base2: usize, mut len2: usize) -> Result<(), E> {
        let own: Vec<T> = self.a[base2..base2 + len2].to_vec();
        // What is left are always the first `len1` of one and the first `len2` of the other, and that is where they go.
        let end = |len1: usize, len2: usize| base1 + len1 + len2;
        self.a[end(len1, len2) - 1] = self.a[base1 + len1 - 1].clone();
        len1 -= 1;
        let mut least = self.gallop;
        'all: {
            if len1 == 0 || len2 == 1 {
                break 'all;
            }
            loop {
                let (mut wins1, mut wins2) = (0isize, 0isize);
                while (wins1 | wins2) < least {
                    let first = self.a[base1 + len1 - 1].clone();
                    if self.is_less(&own[len2 - 1], &first)? {
                        self.a[end(len1, len2) - 1] = first;
                        len1 -= 1;
                        (wins1, wins2) = (wins1 + 1, 0);
                        if len1 == 0 {
                            break 'all;
                        }
                    } else {
                        self.a[end(len1, len2) - 1] = own[len2 - 1].clone();
                        len2 -= 1;
                        (wins1, wins2) = (0, wins2 + 1);
                        if len2 == 1 {
                            break 'all;
                        }
                    }
                }
                loop {
                    let kept = self.gallop_right(&own[len2 - 1], None, base1, len1, len1 - 1)?;
                    let count1 = len1 - kept;
                    if count1 != 0 {
                        self.copy(base1 + kept, end(kept, len2), count1);
                        len1 = kept;
                        if len1 == 0 {
                            break 'all;
                        }
                    }
                    self.a[end(len1, len2) - 1] = own[len2 - 1].clone();
                    len2 -= 1;
                    if len2 == 1 {
                        break 'all;
                    }
                    let first = self.a[base1 + len1 - 1].clone();
                    let kept = self.gallop_left(&first, Some(&own), 0, len2, len2 - 1)?;
                    let count2 = len2 - kept;
                    if count2 != 0 {
                        let to = end(len1, kept);
                        self.a[to..to + count2].clone_from_slice(&own[kept..len2]);
                        len2 = kept;
                        if len2 <= 1 {
                            break 'all;
                        }
                    }
                    self.a[end(len1, len2) - 1] = first;
                    len1 -= 1;
                    if len1 == 0 {
                        break 'all;
                    }
                    least -= 1;
                    if (count1 as isize) < GALLOP && (count2 as isize) < GALLOP {
                        break;
                    }
                }
                least = least.max(0) + 2;
            }
        }
        self.gallop = least.max(1);
        match len2 {
            0 => return Err(INCONSISTENT.to_string().into()),
            1 if len1 > 0 => {
                self.copy(base1, base1 + 1, len1);
                self.a[base1] = own[0].clone();
            }
            _ => self.a[base1..base1 + len2].clone_from_slice(&own[..len2]),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A digest of 2,000 lists of up to 700 numbers, sorted with one of several orders. Most of the orders contradict
    /// themselves, so that the result depends on what is compared, and when.
    fn digest(kind: i64) -> i64 {
        let mut state = kind + 1;
        let mut next = |n: i64| {
            state = state * 1_103_515_245 % 2_147_483_648 + 12_345;
            state / 8 % n
        };
        let mut all = 0i64;
        for _ in 0..2000 {
            let (n, runs) = (next(700), next(60) + 1);
            let mut last = 0;
            let mut list: Vec<i64> = Vec::new();
            for _ in 0..n {
                // Mostly in order, so that parts are merged in larger steps too.
                last = if next(runs) == 0 { next(1000) } else { last + next(3) };
                list.push(last);
            }
            let mut count = 0i64;
            let sorted = sort::<_, String>(&mut list, &mut |a, b| {
                count += 1;
                Ok(match kind {
                    0 => a.cmp(b),
                    1 => (a / 10).cmp(&(b / 10)),
                    2 => ((a - b) % 7).cmp(&0),
                    3 => ((a * 31 + b * 17) % 5).cmp(&2),
                    4 if a % 9 == 0 || b % 9 == 0 => Ordering::Equal,
                    _ => (a % 100).cmp(&(b % 100)),
                })
            });
            let mut add = |x: i64| all = all.wrapping_mul(31).wrapping_add(x);
            add(count);
            match sorted {
                Ok(()) => list.iter().for_each(|x| add(*x)),
                Err(_) => add(-1),
            }
        }
        all
    }

    #[test]
    fn sorts_as_java_does() {
        // From the same in Java 17, with `List.sort`.
        const JAVA: [i64; 5] = [
            6062465610015991251,
            7624592305441962315,
            -1940949603481218302,
            -897880157762088851,
            1085290653850046084,
        ];
        assert_eq!([0, 1, 2, 3, 4].map(digest), JAVA);
    }
}
