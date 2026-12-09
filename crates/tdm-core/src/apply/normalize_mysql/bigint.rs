//! BigInt 이 필요한 두 곳의 10진 정수 처리 (normalize-mysql.ts :259·:282): `BigInt(t).toString()` 은 사칙연산 없이 10진 문자열로,
//! `BigInt(t).toString(2)` 는 분할 정복(10^(288·2^k) 거듭제곱 + Karatsuba 곱셈)으로 바꾼다 — 자리마다 ×10 하면 O(n²) 이다.
//! 그래도 V8 보다 약 10배 느려 판정 12 의 한정된 예외다: 숫자 길이는 서버 한도 MAX_ALTER_SCRIPT(1,000,000자, crates/tdm-server/src/limits.rs)에 묶이고,
//! 그 한도(999,950자리)에서 native 0.59~0.63 초·wasm32 0.51 초, node 0.05~0.06 초다. 크레이트(dashu-int)는 WASM 을 84 KB 늘려 쓰지 않는다

/// 한 limb 에 한 번에 읽는 10진 자리 (10^9 < 2^32)
const CHUNK: usize = 9;
/// 분할 정복의 가장 작은 블록 (10진 자리). 이 길이까지는 묶음마다 ×10^9 로 읽는다
const BLOCK: usize = 288;
/// 이보다 짧은 곱은 학교식으로 한다 (limb)
const KARATSUBA_MIN: usize = 32;

/// TS `BigInt(t).toString()` (t 는 `^[+-]?\d+$`): 부호와 앞 0 을 떼고, 0 이면 부호도 뗀다
pub(super) fn integer_text(t: &str) -> String {
    let (negative, digits) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    match digits.trim_start_matches('0') {
        "" => "0".into(),
        kept if negative => format!("-{kept}"),
        kept => kept.to_owned(),
    }
}

/// TS `BigInt(digits).toString(2)` (digits 는 `^\d+$`)
pub(super) fn to_binary(digits: &str) -> String {
    let digits = digits.trim_start_matches('0').as_bytes();
    // pows[k] = 10^(BLOCK·2^k): 나누는 자리마다 하나씩, 제곱해 만든다
    let mut pows = vec![small_to_limbs(format!("1{}", "0".repeat(BLOCK)).as_bytes())];
    while BLOCK << pows.len() < digits.len() {
        let last = pows.last().map(|p| mul(p, p)).unwrap_or_default();
        pows.push(last);
    }
    match convert(digits, &pows).split_last() {
        None => "0".into(),
        Some((top, rest)) => {
            let mut out = format!("{top:b}");
            for limb in rest.iter().rev() {
                out.push_str(&format!("{limb:032b}"));
            }
            out
        }
    }
}

/// 자리 수보다 작은 가장 큰 BLOCK·2^k 에서 나눈다: 높은 쪽 × 10^(BLOCK·2^k) + 낮은 쪽
fn convert(digits: &[u8], pows: &[Vec<u32>]) -> Vec<u32> {
    let Some(k) = (0..pows.len()).rev().find(|&k| BLOCK << k < digits.len()) else {
        return small_to_limbs(digits);
    };
    let (high, low) = digits.split_at(digits.len() - (BLOCK << k));
    let mut out = mul(&convert(high, pows), &pows[k]);
    add_at(&mut out, &convert(low, pows), 0);
    trim(out)
}

/// 짧은 10진 자리 → limb (작은 쪽이 앞). 앞에서부터 아홉 자리씩 ×10^9 + 묶음
fn small_to_limbs(digits: &[u8]) -> Vec<u32> {
    let (head, rest) = digits.split_at(digits.len() % CHUNK);
    let mut limbs: Vec<u32> = Vec::new();
    for chunk in std::iter::once(head)
        .filter(|c| !c.is_empty())
        .chain(rest.chunks(CHUNK))
    {
        let scale = 10u64.pow(chunk.len() as u32);
        let mut carry = chunk.iter().fold(0u64, |v, d| {
            v * 10 + u64::from(char::from(*d).to_digit(10).unwrap_or(0))
        });
        for limb in &mut limbs {
            let t = u64::from(*limb) * scale + carry;
            *limb = t as u32;
            carry = t >> 32;
        }
        if carry != 0 {
            limbs.push(carry as u32);
        }
    }
    trim(limbs)
}

/// 곱 (Karatsuba). 결과 끝의 0 limb 는 뗀다
pub(super) fn mul(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (a, b) = (trimmed(a), trimmed(b));
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    if b.len() < KARATSUBA_MIN {
        return schoolbook(a, b);
    }
    if a.len() >= 2 * b.len() {
        // 길이가 크게 다르면 a 를 b 길이씩 잘라 곱해 더한다
        let mut out = Vec::with_capacity(a.len() + b.len());
        for (i, part) in a.chunks(b.len()).enumerate() {
            add_at(&mut out, &mul(part, b), i * b.len());
        }
        return trim(out);
    }
    let half = a.len() / 2; // a.len() < 2·b.len() 이라 half < b.len()
    let ((a0, a1), (b0, b1)) = (a.split_at(half), b.split_at(half));
    let (z0, z2) = (mul(a0, b0), mul(a1, b1));
    let z1 = sub(&sub(&mul(&add(a0, a1), &add(b0, b1)), &z0), &z2);
    let mut out = z0;
    add_at(&mut out, &z1, half);
    add_at(&mut out, &z2, 2 * half);
    trim(out)
}

/// 학교식 곱. 결과 끝의 0 limb 는 뗀다
pub(super) fn schoolbook(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let row = &mut out[i..];
        let mut carry = 0u64;
        for (slot, &y) in row.iter_mut().zip(b) {
            let t = u64::from(x) * u64::from(y) + u64::from(*slot) + carry;
            *slot = t as u32;
            carry = t >> 32;
        }
        if let Some(slot) = row.get_mut(b.len()) {
            *slot = carry as u32;
        }
    }
    trim(out)
}

fn add(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = a.to_vec();
    add_at(&mut out, b, 0);
    out
}

/// out += x · 2^(32·at)
fn add_at(out: &mut Vec<u32>, x: &[u32], at: usize) {
    if out.len() < at + x.len() {
        out.resize(at + x.len(), 0);
    }
    let mut carry = 0u64;
    for (k, slot) in out[at..].iter_mut().enumerate() {
        if k >= x.len() && carry == 0 {
            return;
        }
        let t = u64::from(*slot) + x.get(k).map_or(0, |v| u64::from(*v)) + carry;
        *slot = t as u32;
        carry = t >> 32;
    }
    if carry != 0 {
        out.push(carry as u32);
    }
}

/// a - b (a ≥ b)
fn sub(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = a.to_vec();
    let mut borrow = 0i64;
    for (k, slot) in out.iter_mut().enumerate() {
        if k >= b.len() && borrow == 0 {
            break;
        }
        let t = i64::from(*slot) - b.get(k).map_or(0, |v| i64::from(*v)) - borrow;
        *slot = t as u32; // 음수면 2^32 를 더한 값의 아래 32비트
        borrow = i64::from(t < 0);
    }
    trim(out)
}

fn trimmed(a: &[u32]) -> &[u32] {
    &a[..a.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1)]
}

fn trim(mut v: Vec<u32>) -> Vec<u32> {
    v.truncate(trimmed(&v).len());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 자리마다 ×10 + d 로 바꾸는 단순한 기준 (to_binary 와 독립)
    fn reference(digits: &str) -> String {
        let mut limbs: Vec<u32> = Vec::new();
        for d in digits.bytes() {
            let mut carry = u64::from(d - b'0');
            for limb in &mut limbs {
                let t = u64::from(*limb) * 10 + carry;
                *limb = t as u32;
                carry = t >> 32;
            }
            if carry != 0 {
                limbs.push(carry as u32);
            }
        }
        while limbs.last() == Some(&0) {
            limbs.pop();
        }
        match limbs.split_last() {
            None => "0".into(),
            Some((top, rest)) => {
                let mut out = format!("{top:b}");
                for limb in rest.iter().rev() {
                    out.push_str(&format!("{limb:032b}"));
                }
                out
            }
        }
    }

    /// 재현 가능한 의사 난수 (xorshift)
    fn digits(len: usize, seed: u64) -> String {
        let mut x = seed | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                char::from(b'0' + (x % 10) as u8)
            })
            .collect()
    }

    #[test]
    fn integer_text_is_bigint_to_string() {
        for (t, out) in [
            ("0", "0"),
            ("-0", "0"),
            ("+0", "0"),
            ("-000", "0"),
            ("007", "7"),
            ("-007", "-7"),
            ("+5", "5"),
            (
                "123456789012345678901234567890",
                "123456789012345678901234567890",
            ),
            (
                "-123456789012345678901234567890",
                "-123456789012345678901234567890",
            ),
        ] {
            assert_eq!(integer_text(t), out, "{t}");
        }
    }

    #[test]
    fn to_binary_matches_u128() {
        for n in [
            0u128,
            1,
            2,
            5,
            255,
            256,
            u128::from(u64::MAX),
            u128::from(u64::MAX) + 2,
            u128::MAX,
        ] {
            assert_eq!(to_binary(&n.to_string()), format!("{n:b}"), "{n}");
        }
        assert_eq!(to_binary("0005"), "101");
        assert_eq!(to_binary("000"), "0");
        assert_eq!(to_binary(&format!("{}1", "0".repeat(5000))), "1");
    }

    /// 블록 경계(288 자리)와 거듭제곱 경계마다 기준과 같다
    #[test]
    fn to_binary_matches_the_reference_across_boundaries() {
        for (k, len) in [
            1, 9, 10, 31, 287, 288, 289, 575, 576, 577, 1000, 1152, 1153, 2500, 4609, 6000,
        ]
        .into_iter()
        .enumerate()
        {
            let text = digits(len, 0x9E37_79B9_7F4A_7C15 + k as u64);
            assert_eq!(to_binary(&text), reference(&text), "{len} 자리");
        }
        let nines = "9".repeat(3000);
        assert_eq!(to_binary(&nines), reference(&nines));
        let power = format!("1{}", "0".repeat(2304));
        assert_eq!(to_binary(&power), reference(&power));
    }

    #[test]
    fn karatsuba_matches_schoolbook() {
        let limbs = |len: usize, seed: u64| -> Vec<u32> {
            let mut x = seed | 1;
            (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u32
                })
                .collect()
        };
        for (a, b) in [
            (32, 32),
            (33, 32),
            (64, 40),
            (100, 31),
            (200, 199),
            (257, 64),
            (500, 130),
            (1000, 999),
        ] {
            let x = limbs(a, a as u64 * 7919);
            let y = limbs(b, b as u64 * 104_729);
            assert_eq!(mul(&x, &y), schoolbook(&x, &y), "{a}×{b}");
            assert_eq!(mul(&y, &x), schoolbook(&x, &y), "{b}×{a}");
        }
        let all_ones = vec![u32::MAX; 300];
        assert_eq!(mul(&all_ones, &all_ones), schoolbook(&all_ones, &all_ones));
        assert_eq!(mul(&[], &all_ones), Vec::<u32>::new());
    }
}
