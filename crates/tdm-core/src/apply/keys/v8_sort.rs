//! V8 Array.prototype.sort 를 그대로 옮긴다 (node 24 = V8 13.6, third_party/v8/builtins/array-sort.tq 의 TimSort). sort_indexes 의 비교 함수는
//! 전순서가 아니어서(문장 앞 키끼리 원래 순서를 지키는 규칙) 결과가 정렬 알고리즘에 달린다 (판정 9). 배포(node:24-bookworm-slim)·CI 는 node 24 다 —
//! node 26 은 8개 미만을 BinaryInsertionSort 하나로 정렬해 결과가 다를 수 있다. 원소는 자리(usize) 같은 Copy 값이고 less(a, b) 는 V8 의 `Compare(a, b) < 0` 이다
use std::cmp::min;

/// kMinGallopWins
const MIN_GALLOP_WINS: usize = 7;
/// ComputeMinRunLength 가 run 길이를 줄이기 시작하는 크기
const MIN_MERGE: usize = 64;

#[derive(Clone, Copy)]
struct Run {
    base: usize,
    len: usize,
}

/// 합치기가 끝난 길 (V8 의 label Succeed·CopyB/CopyA)
enum End {
    Succeed,
    CopyRest,
}

struct SortState<'a, T, F> {
    work: &'a mut [T],
    less: F,
    min_gallop: usize,
    runs: Vec<Run>,
}

/// V8 ArrayTimSortImpl. less 가 오류를 내면 그 자리에서 멈춘다 (JS 비교 함수가 던지면 sort 가 멈추는 것과 같다)
pub fn v8_sort<T: Copy, E>(
    work: &mut [T],
    less: impl FnMut(T, T) -> Result<bool, E>,
) -> Result<(), E> {
    let length = work.len();
    if length < 2 {
        return Ok(());
    }
    let mut s = SortState {
        work,
        less,
        min_gallop: MIN_GALLOP_WINS,
        runs: Vec::new(),
    };
    let min_run = min_run_length(length);
    let (mut low, mut remaining) = (0, length);
    while remaining != 0 {
        let mut run = s.count_and_make_run(low, low + remaining)?;
        if run < min_run {
            let forced = min(min_run, remaining);
            s.binary_insertion_sort(low, low + run, low + forced)?;
            run = forced;
        }
        s.runs.push(Run {
            base: low,
            len: run,
        });
        s.merge_collapse()?;
        low += run;
        remaining -= run;
    }
    s.merge_force_collapse()
}

fn min_run_length(length: usize) -> usize {
    let (mut n, mut r) = (length, 0);
    while n >= MIN_MERGE {
        r |= n & 1;
        n >>= 1;
    }
    n + r
}

impl<T: Copy, E, F: FnMut(T, T) -> Result<bool, E>> SortState<'_, T, F> {
    /// low 부터의 run 길이. 엄격히 내려가는 run 은 뒤집는다
    fn count_and_make_run(&mut self, low_arg: usize, high: usize) -> Result<usize, E> {
        let low = low_arg + 1;
        if low == high {
            return Ok(1);
        }
        let mut run = 2;
        let element_low = self.work[low];
        let is_descending = (self.less)(element_low, self.work[low - 1])?;
        let mut previous = element_low;
        for idx in low + 1..high {
            let current = self.work[idx];
            if (self.less)(current, previous)? != is_descending {
                break;
            }
            previous = current;
            run += 1;
        }
        if is_descending {
            self.work[low_arg..low_arg + run].reverse();
        }
        Ok(run)
    }

    /// [low, start) 는 이미 정렬되어 있다 (start == low 면 모른다)
    fn binary_insertion_sort(
        &mut self,
        low: usize,
        start_arg: usize,
        high: usize,
    ) -> Result<(), E> {
        let first = if low == start_arg {
            start_arg + 1
        } else {
            start_arg
        };
        for start in first..high {
            let (mut left, mut right) = (low, start);
            let pivot = self.work[right];
            while left < right {
                let mid = left + ((right - left) >> 1);
                if (self.less)(pivot, self.work[mid])? {
                    right = mid;
                } else {
                    left = mid + 1;
                }
            }
            self.work.copy_within(left..start, left + 1);
            self.work[left] = pivot;
        }
        Ok(())
    }

    fn run_invariant_established(&self, n: usize) -> bool {
        n < 2 || self.runs[n - 2].len > self.runs[n - 1].len + self.runs[n].len
    }

    fn merge_collapse(&mut self) -> Result<(), E> {
        while self.runs.len() > 1 {
            let mut n = self.runs.len() - 2;
            if !self.run_invariant_established(n + 1) || !self.run_invariant_established(n) {
                if self.runs[n - 1].len < self.runs[n + 1].len {
                    n -= 1;
                }
                self.merge_at(n)?;
            } else if self.runs[n].len <= self.runs[n + 1].len {
                self.merge_at(n)?;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn merge_force_collapse(&mut self) -> Result<(), E> {
        while self.runs.len() > 1 {
            let mut n = self.runs.len() - 2;
            if n > 0 && self.runs[n - 1].len < self.runs[n + 1].len {
                n -= 1;
            }
            self.merge_at(n)?;
        }
        Ok(())
    }

    /// 쌓인 run i 와 i + 1 을 합친다
    fn merge_at(&mut self, i: usize) -> Result<(), E> {
        let Run {
            base: mut base_a,
            len: mut len_a,
        } = self.runs[i];
        let Run {
            base: base_b,
            len: len_b,
        } = self.runs[i + 1];
        self.runs[i].len = len_a + len_b;
        // i 가 끝에서 세 번째면 마지막 run 이 i + 1 자리로 온다
        self.runs.remove(i + 1);
        let k = gallop_right(
            &mut self.less,
            self.work,
            self.work[base_b],
            base_a,
            len_a,
            0,
        )?;
        base_a += k;
        len_a -= k;
        if len_a == 0 {
            return Ok(());
        }
        let key_left = self.work[base_a + len_a - 1];
        let len_b = gallop_left(
            &mut self.less,
            self.work,
            key_left,
            base_b,
            len_b,
            len_b - 1,
        )?;
        if len_b == 0 {
            return Ok(());
        }
        if len_a <= len_b {
            self.merge_low(base_a, len_a, base_b, len_b)
        } else {
            self.merge_high(base_a, len_a, base_b, len_b)
        }
    }

    fn merge_low(
        &mut self,
        base_a: usize,
        len_a: usize,
        base_b: usize,
        len_b: usize,
    ) -> Result<(), E> {
        let (mut len_a, mut len_b) = (len_a, len_b);
        let temp: Vec<T> = self.work[base_a..base_a + len_a].to_vec();
        let (mut dest, mut cursor_temp, mut cursor_b) = (base_a, 0, base_b);
        self.work[dest] = self.work[cursor_b];
        dest += 1;
        cursor_b += 1;
        let end = 'merge: {
            len_b -= 1;
            if len_b == 0 {
                break 'merge End::Succeed;
            }
            if len_a == 1 {
                break 'merge End::CopyRest;
            }
            let mut min_gallop = self.min_gallop;
            loop {
                let (mut wins_a, mut wins_b) = (0, 0);
                // 한쪽이 잇달아 이길 때까지는 하나씩 견준다
                loop {
                    if (self.less)(self.work[cursor_b], temp[cursor_temp])? {
                        self.work[dest] = self.work[cursor_b];
                        (dest, cursor_b, wins_b, wins_a) = (dest + 1, cursor_b + 1, wins_b + 1, 0);
                        len_b -= 1;
                        if len_b == 0 {
                            break 'merge End::Succeed;
                        }
                        if wins_b >= min_gallop {
                            break;
                        }
                    } else {
                        self.work[dest] = temp[cursor_temp];
                        (dest, cursor_temp, wins_a, wins_b) =
                            (dest + 1, cursor_temp + 1, wins_a + 1, 0);
                        len_a -= 1;
                        if len_a == 1 {
                            break 'merge End::CopyRest;
                        }
                        if wins_a >= min_gallop {
                            break;
                        }
                    }
                }
                // 한쪽이 계속 이기면 뛰어서(gallop) 옮긴다
                min_gallop += 1;
                let mut is_first = true;
                while wins_a >= MIN_GALLOP_WINS || wins_b >= MIN_GALLOP_WINS || is_first {
                    is_first = false;
                    min_gallop = min_gallop.saturating_sub(1).max(1);
                    self.min_gallop = min_gallop;
                    wins_a = gallop_right(
                        &mut self.less,
                        &temp,
                        self.work[cursor_b],
                        cursor_temp,
                        len_a,
                        0,
                    )?;
                    if wins_a > 0 {
                        self.work[dest..dest + wins_a]
                            .copy_from_slice(&temp[cursor_temp..cursor_temp + wins_a]);
                        (dest, cursor_temp) = (dest + wins_a, cursor_temp + wins_a);
                        len_a -= wins_a;
                        if len_a == 1 {
                            break 'merge End::CopyRest;
                        }
                        // 비교 함수가 일관되면 없는 일이지만 V8 도 그렇게 믿지 않는다
                        if len_a == 0 {
                            break 'merge End::Succeed;
                        }
                    }
                    self.work[dest] = self.work[cursor_b];
                    (dest, cursor_b) = (dest + 1, cursor_b + 1);
                    len_b -= 1;
                    if len_b == 0 {
                        break 'merge End::Succeed;
                    }
                    wins_b = gallop_left(
                        &mut self.less,
                        self.work,
                        temp[cursor_temp],
                        cursor_b,
                        len_b,
                        0,
                    )?;
                    if wins_b > 0 {
                        self.work.copy_within(cursor_b..cursor_b + wins_b, dest);
                        (dest, cursor_b) = (dest + wins_b, cursor_b + wins_b);
                        len_b -= wins_b;
                        if len_b == 0 {
                            break 'merge End::Succeed;
                        }
                    }
                    self.work[dest] = temp[cursor_temp];
                    (dest, cursor_temp) = (dest + 1, cursor_temp + 1);
                    len_a -= 1;
                    if len_a == 1 {
                        break 'merge End::CopyRest;
                    }
                }
                // 뛰기를 그만두면 다음에는 더 늦게 뛴다
                min_gallop += 1;
                self.min_gallop = min_gallop;
            }
        };
        match end {
            End::Succeed => {
                if len_a > 0 {
                    self.work[dest..dest + len_a]
                        .copy_from_slice(&temp[cursor_temp..cursor_temp + len_a]);
                }
            }
            End::CopyRest => {
                // A 의 마지막 원소가 합친 끝에 온다
                self.work.copy_within(cursor_b..cursor_b + len_b, dest);
                self.work[dest + len_b] = temp[cursor_temp];
            }
        }
        Ok(())
    }

    /// 뒤에서부터 합친다. cursor_a 는 base_a - 1 까지 내려가므로 자리를 isize 로 센다
    fn merge_high(
        &mut self,
        base_a: usize,
        len_a: usize,
        base_b: usize,
        len_b: usize,
    ) -> Result<(), E> {
        let (mut len_a, mut len_b) = (len_a, len_b);
        let temp: Vec<T> = self.work[base_b..base_b + len_b].to_vec();
        let at = |k: isize| usize::try_from(k).unwrap_or_default();
        let mut dest = (base_b + len_b - 1) as isize;
        let mut cursor_temp = len_b as isize - 1;
        let mut cursor_a = (base_a + len_a - 1) as isize;
        self.work[at(dest)] = self.work[at(cursor_a)];
        dest -= 1;
        cursor_a -= 1;
        let end = 'merge: {
            len_a -= 1;
            if len_a == 0 {
                break 'merge End::Succeed;
            }
            if len_b == 1 {
                break 'merge End::CopyRest;
            }
            let mut min_gallop = self.min_gallop;
            loop {
                let (mut wins_a, mut wins_b) = (0, 0);
                loop {
                    if (self.less)(temp[at(cursor_temp)], self.work[at(cursor_a)])? {
                        self.work[at(dest)] = self.work[at(cursor_a)];
                        (dest, cursor_a, wins_a, wins_b) = (dest - 1, cursor_a - 1, wins_a + 1, 0);
                        len_a -= 1;
                        if len_a == 0 {
                            break 'merge End::Succeed;
                        }
                        if wins_a >= min_gallop {
                            break;
                        }
                    } else {
                        self.work[at(dest)] = temp[at(cursor_temp)];
                        (dest, cursor_temp, wins_b, wins_a) =
                            (dest - 1, cursor_temp - 1, wins_b + 1, 0);
                        len_b -= 1;
                        if len_b == 1 {
                            break 'merge End::CopyRest;
                        }
                        if wins_b >= min_gallop {
                            break;
                        }
                    }
                }
                min_gallop += 1;
                let mut is_first = true;
                while wins_a >= MIN_GALLOP_WINS || wins_b >= MIN_GALLOP_WINS || is_first {
                    is_first = false;
                    min_gallop = min_gallop.saturating_sub(1).max(1);
                    self.min_gallop = min_gallop;
                    let k = gallop_right(
                        &mut self.less,
                        self.work,
                        temp[at(cursor_temp)],
                        base_a,
                        len_a,
                        len_a - 1,
                    )?;
                    wins_a = len_a - k;
                    if wins_a > 0 {
                        dest -= wins_a as isize;
                        cursor_a -= wins_a as isize;
                        let from = at(cursor_a + 1);
                        self.work.copy_within(from..from + wins_a, at(dest + 1));
                        len_a -= wins_a;
                        if len_a == 0 {
                            break 'merge End::Succeed;
                        }
                    }
                    self.work[at(dest)] = temp[at(cursor_temp)];
                    (dest, cursor_temp) = (dest - 1, cursor_temp - 1);
                    len_b -= 1;
                    if len_b == 1 {
                        break 'merge End::CopyRest;
                    }
                    let k = gallop_left(
                        &mut self.less,
                        &temp,
                        self.work[at(cursor_a)],
                        0,
                        len_b,
                        len_b - 1,
                    )?;
                    wins_b = len_b - k;
                    if wins_b > 0 {
                        dest -= wins_b as isize;
                        cursor_temp -= wins_b as isize;
                        let (from, to) = (at(cursor_temp + 1), at(dest + 1));
                        self.work[to..to + wins_b].copy_from_slice(&temp[from..from + wins_b]);
                        len_b -= wins_b;
                        if len_b == 1 {
                            break 'merge End::CopyRest;
                        }
                        if len_b == 0 {
                            break 'merge End::Succeed;
                        }
                    }
                    self.work[at(dest)] = self.work[at(cursor_a)];
                    (dest, cursor_a) = (dest - 1, cursor_a - 1);
                    len_a -= 1;
                    if len_a == 0 {
                        break 'merge End::Succeed;
                    }
                }
                min_gallop += 1;
                self.min_gallop = min_gallop;
            }
        };
        match end {
            End::Succeed => {
                if len_b > 0 {
                    let to = at(dest - (len_b as isize - 1));
                    self.work[to..to + len_b].copy_from_slice(&temp[..len_b]);
                }
            }
            End::CopyRest => {
                // B 의 첫 원소가 합친 앞에 온다
                dest -= len_a as isize;
                cursor_a -= len_a as isize;
                let (from, to) = (at(cursor_a + 1), at(dest + 1));
                self.work.copy_within(from..from + len_a, to);
                self.work[at(dest)] = temp[at(cursor_temp)];
            }
        }
        Ok(())
    }
}

/// 정렬된 array[base..base + length] 에서 key 가 들어갈 자리: 같은 원소가 있으면 그 가장 왼쪽 (array[base + k - 1] < key <= array[base + k]).
/// hint 에서 뛰며 찾는다. V8 의 Smi 넘침 처리(offset <= 0)는 isize 에서 일어나지 않는다
fn gallop_left<T: Copy, E>(
    less: &mut impl FnMut(T, T) -> Result<bool, E>,
    array: &[T],
    key: T,
    base: usize,
    length: usize,
    hint: usize,
) -> Result<usize, E> {
    let item = |k: isize| array[base + usize::try_from(k).unwrap_or_default()];
    let (length, hint) = (length as isize, hint as isize);
    let (mut last_ofs, mut offset) = (0isize, 1isize);
    if less(item(hint), key)? {
        // a[hint] < key: 오른쪽으로 뛴다
        let max_ofs = length - hint;
        while offset < max_ofs && less(item(hint + offset), key)? {
            last_ofs = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(max_ofs);
        (last_ofs, offset) = (last_ofs + hint, offset + hint);
    } else {
        // key <= a[hint]: 왼쪽으로 뛴다
        let max_ofs = hint + 1;
        while offset < max_ofs && !less(item(hint - offset), key)? {
            last_ofs = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(max_ofs);
        (last_ofs, offset) = (hint - offset, hint - last_ofs);
    }
    // a[last_ofs] < key <= a[offset] 사이를 반으로 나눠 찾는다
    last_ofs += 1;
    while last_ofs < offset {
        let m = last_ofs + ((offset - last_ofs) >> 1);
        if less(item(m), key)? {
            last_ofs = m + 1;
        } else {
            offset = m;
        }
    }
    Ok(usize::try_from(offset).unwrap_or_default())
}

/// gallop_left 와 같되 같은 원소가 있으면 그 가장 오른쪽 다음 자리 (array[base + k - 1] <= key < array[base + k])
fn gallop_right<T: Copy, E>(
    less: &mut impl FnMut(T, T) -> Result<bool, E>,
    array: &[T],
    key: T,
    base: usize,
    length: usize,
    hint: usize,
) -> Result<usize, E> {
    let item = |k: isize| array[base + usize::try_from(k).unwrap_or_default()];
    let (length, hint) = (length as isize, hint as isize);
    let (mut last_ofs, mut offset) = (0isize, 1isize);
    if less(key, item(hint))? {
        // key < a[hint]: 왼쪽으로 뛴다
        let max_ofs = hint + 1;
        while offset < max_ofs && less(key, item(hint - offset))? {
            last_ofs = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(max_ofs);
        (last_ofs, offset) = (hint - offset, hint - last_ofs);
    } else {
        // a[hint] <= key: 오른쪽으로 뛴다
        let max_ofs = length - hint;
        while offset < max_ofs && !less(key, item(hint + offset))? {
            last_ofs = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(max_ofs);
        (last_ofs, offset) = (last_ofs + hint, offset + hint);
    }
    last_ofs += 1;
    while last_ofs < offset {
        let m = last_ofs + ((offset - last_ofs) >> 1);
        if less(key, item(m))? {
            offset = m;
        } else {
            last_ofs = m + 1;
        }
    }
    Ok(usize::try_from(offset).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::*;

    /// TS 탐침(v8sort.mjs)의 비교 함수: 전순서가 아니거나(random·noisy) 같은 값이 많다(ties)
    fn compare(kind: &str, a: i64, b: i64) -> i64 {
        let pair = |f: &dyn Fn(i64, i64) -> i64| match a.cmp(&b) {
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Less => f(a, b),
            std::cmp::Ordering::Greater => -f(b, a),
        };
        match kind {
            "random" => pair(&|lo, hi| (lo * 7919 + hi * 104729) % 3 - 1),
            "noisy" => pair(&|lo, hi| if (lo * 31 + hi * 17) % 23 == 0 { 1 } else { -1 }),
            "total" => a - b,
            _ => a % 7 - b % 7,
        }
    }

    /// 앞 무리 뒤에 뒤 무리를 잇는다
    fn split(n: i64, is_front: impl Fn(i64) -> bool) -> (Vec<i64>, Vec<i64>) {
        (0..n).partition(|&x| is_front(x))
    }

    fn input(kind: &str, n: i64) -> Vec<i64> {
        let all = 0..n;
        match kind {
            "ascending" => all.collect(),
            "descending" => all.rev().collect(),
            "blocks" => {
                let (even, odd) = split(n, |x| (x / 10) % 2 == 0);
                even.into_iter().chain(odd).collect()
            }
            // 100 개씩 번갈아 이기는 두 run (뛰기 모드)
            "streaks" => {
                let (even, odd) = split(n, |x| (x / 100) % 2 == 0);
                even.into_iter().chain(odd).collect()
            }
            // 뒤 run 이 짧다 (merge_high)
            "tail" => {
                let (front, back) = split(n, |x| x % 9 != 0);
                front.into_iter().chain(back.into_iter().rev()).collect()
            }
            _ => all.map(|k| k * 7919 % n).collect(),
        }
    }

    fn sorted(cmp: &str, kind: &str, n: i64) -> Vec<i64> {
        let mut list = input(kind, n);
        v8_sort(&mut list, |a, b| {
            Ok::<bool, Infallible>(compare(cmp, a, b) < 0)
        })
        .unwrap();
        list
    }

    /// TS 탐침의 FNV-1a 해시 (`Math.imul(h ^ x, 16777619) >>> 0`)
    fn fnv(list: &[i64]) -> u32 {
        list.iter().fold(2_166_136_261u32, |h, &x| {
            (h ^ x as u32).wrapping_mul(16_777_619)
        })
    }

    /// node 24·26 (n >= 8 은 같은 TimSort) 의 결과 해시
    const EXPECTED: [(i64, &str, &str, u32); 72] = [
        (8, "random", "ascending", 338295131),
        (8, "random", "descending", 3326069803),
        (8, "random", "blocks", 338295131),
        (8, "noisy", "ascending", 646931311),
        (8, "noisy", "descending", 646931311),
        (8, "noisy", "blocks", 646931311),
        (8, "ties", "ascending", 933360351),
        (8, "ties", "descending", 4125878173),
        (8, "ties", "blocks", 933360351),
        (10, "random", "ascending", 3241096182),
        (10, "random", "descending", 2224642908),
        (10, "random", "blocks", 3241096182),
        (10, "noisy", "ascending", 1025818826),
        (10, "noisy", "descending", 1039984196),
        (10, "noisy", "blocks", 1025818826),
        (10, "ties", "ascending", 559339576),
        (10, "ties", "descending", 4156541466),
        (10, "ties", "blocks", 559339576),
        (33, "random", "ascending", 643922117),
        (33, "random", "descending", 2270457769),
        (33, "random", "blocks", 3583458555),
        (33, "noisy", "ascending", 1470427585),
        (33, "noisy", "descending", 3284811977),
        (33, "noisy", "blocks", 3055383671),
        (33, "ties", "ascending", 3338746919),
        (33, "ties", "descending", 2917120639),
        (33, "ties", "blocks", 2204211401),
        (63, "random", "ascending", 3798098404),
        (63, "random", "descending", 9431988),
        (63, "random", "blocks", 2480399902),
        (63, "noisy", "ascending", 661771590),
        (63, "noisy", "descending", 214515700),
        (63, "noisy", "blocks", 810325396),
        (63, "ties", "ascending", 2541483136),
        (63, "ties", "descending", 586098616),
        (63, "ties", "blocks", 608660406),
        (64, "random", "ascending", 1909667601),
        (64, "random", "descending", 406346437),
        (64, "random", "blocks", 2477684569),
        (64, "noisy", "ascending", 2266059643),
        (64, "noisy", "descending", 3279853159),
        (64, "noisy", "blocks", 3190811211),
        (64, "ties", "ascending", 1377991167),
        (64, "ties", "descending", 2503614021),
        (64, "ties", "blocks", 1473891485),
        (65, "random", "ascending", 3304937411),
        (65, "random", "descending", 679010383),
        (65, "random", "blocks", 2294901289),
        (65, "noisy", "ascending", 3529170037),
        (65, "noisy", "descending", 1762246853),
        (65, "noisy", "blocks", 840313309),
        (65, "ties", "ascending", 551020813),
        (65, "ties", "descending", 3959805489),
        (65, "ties", "blocks", 1857129235),
        (100, "random", "ascending", 252017883),
        (100, "random", "descending", 2882264073),
        (100, "random", "blocks", 2595578439),
        (100, "noisy", "ascending", 2674629801),
        (100, "noisy", "descending", 3370855463),
        (100, "noisy", "blocks", 3069126843),
        (100, "ties", "ascending", 1954655201),
        (100, "ties", "descending", 1743371003),
        (100, "ties", "blocks", 3083852985),
        (200, "random", "ascending", 3179718039),
        (200, "random", "descending", 1687825597),
        (200, "random", "blocks", 1171410739),
        (200, "noisy", "ascending", 2367896109),
        (200, "noisy", "descending", 1747286975),
        (200, "noisy", "blocks", 1186745907),
        (200, "ties", "ascending", 3601802429),
        (200, "ties", "descending", 4036813653),
        (200, "ties", "blocks", 1566319737),
    ];

    /// 전순서가 아닌 비교 함수에서도 V8 과 같은 결과 (run 찾기·뒤집기·뛰기·합치기를 모두 지난다)
    #[test]
    fn matches_v8_on_inconsistent_comparators() {
        for (n, cmp, kind, hash) in EXPECTED {
            assert_eq!(fnv(&sorted(cmp, kind, n)), hash, "{n} {cmp} {kind}");
        }
    }

    /// 큰 입력: 뛰기(gallop)·merge_high 를 많이 지난다 (node 26.14 = V8 14.6 탐침, n >= 8 은 node 24 와 같은 TimSort)
    const GALLOPING: [(i64, &str, &str, u32); 24] = [
        (1000, "total", "streaks", 2691360765),
        (1000, "total", "tail", 2691360765),
        (1000, "total", "shuffled", 2691360765),
        (1000, "random", "streaks", 2485456715),
        (1000, "random", "tail", 2597654395),
        (1000, "random", "shuffled", 4259422345),
        (1000, "noisy", "streaks", 4274396625),
        (1000, "noisy", "tail", 2892155757),
        (1000, "noisy", "shuffled", 1813253405),
        (1000, "ties", "streaks", 1156821047),
        (1000, "ties", "tail", 1693510477),
        (1000, "ties", "shuffled", 3361474237),
        (3001, "total", "streaks", 1514951535),
        (3001, "total", "tail", 1514951535),
        (3001, "total", "shuffled", 1514951535),
        (3001, "random", "streaks", 144293415),
        (3001, "random", "tail", 3600347443),
        (3001, "random", "shuffled", 2522743951),
        (3001, "noisy", "streaks", 3371203587),
        (3001, "noisy", "tail", 1260106967),
        (3001, "noisy", "shuffled", 1158631391),
        (3001, "ties", "streaks", 311444429),
        (3001, "ties", "tail", 2310496353),
        (3001, "ties", "shuffled", 2132479069),
    ];

    #[test]
    fn matches_v8_while_galloping() {
        for (n, cmp, kind, hash) in GALLOPING {
            assert_eq!(fnv(&sorted(cmp, kind, n)), hash, "{n} {cmp} {kind}");
        }
    }

    #[test]
    fn matches_v8_arrays_exactly() {
        let random = [
            1, 0, 5, 2, 9, 12, 15, 18, 21, 24, 27, 30, 4, 7, 10, 13, 16, 19, 3, 6, 32, 29, 26, 23,
            20, 17, 14, 11, 8, 22, 25, 28, 31,
        ];
        assert_eq!(sorted("random", "ascending", 33), random);
        let noisy = [
            0, 1, 2, 4, 3, 5, 8, 6, 7, 9, 20, 21, 10, 11, 13, 14, 16, 18, 22, 30, 32, 34, 36, 38,
            46, 23, 24, 25, 59, 27, 50, 26, 28, 54, 29, 40, 41, 42, 43, 44, 45, 47, 48, 49, 52, 56,
            60, 62, 12, 15, 17, 19, 31, 33, 35, 37, 39, 51, 57, 58, 63, 53, 55, 61,
        ];
        assert_eq!(sorted("noisy", "blocks", 64), noisy);
    }

    /// 전순서면 안정 정렬이다 (같은 값은 원래 순서)
    #[test]
    fn sorts_stably_with_total_orders() {
        let mut list: Vec<(u8, usize)> = (0..300).map(|k| ((k * 37 % 11) as u8, k)).collect();
        let mut expected = list.clone();
        expected.sort_by_key(|x| x.0);
        v8_sort(&mut list, |a, b| Ok::<bool, Infallible>(a.0 < b.0)).unwrap();
        assert_eq!(list, expected);
    }

    /// 비교 함수의 오류는 그대로 돌려준다
    #[test]
    fn stops_at_the_first_error() {
        let mut list = vec![3, 1, 2];
        assert_eq!(
            v8_sort(&mut list, |_, _| Err::<bool, &str>("멈춤")),
            Err("멈춤")
        );
        let mut one = vec![1];
        assert_eq!(
            v8_sort(&mut one, |_, _| Err::<bool, &str>("부르지 않는다")),
            Ok(())
        );
    }
}
