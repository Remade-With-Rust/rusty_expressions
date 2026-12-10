//! Compile-time search optimizations: facts about a program that let a search
//! skip start positions it can prove cannot match.
//!
//! The first-byte [`Lead`](super::opcode::Lead) filter answers "can a match
//! begin with this byte". This module answers a stronger question: "is there a
//! byte sequence that *every* match must contain, and how far from the start".
//! A pattern like `[\w.]+@[\w.]+\.\w+` must contain `@`; in prose that is rare,
//! so finding it first and working backwards skips almost every start position.

extern crate alloc;

use alloc::vec::Vec;

use super::ast::CharClass;
use super::opcode::{Inst, Program};
use super::syntax::Options;

/// A byte sequence every match must contain, with its distance from the match
/// start, and optionally the class run that must immediately precede it.
#[derive(Clone, Debug)]
pub struct ReqLit {
    /// The required bytes. Never empty.
    pub bytes: Vec<u8>,
    /// Smallest possible distance from match start to `bytes`.
    pub min_dist: u32,
    /// Largest possible distance, or `None` when unbounded.
    pub max_dist: Option<u32>,
    /// pc of a `Class` that forms an unbounded run immediately before the
    /// literal, when the literal's first byte is *not* in that class.
    ///
    /// That combination is what makes an unbounded distance usable: the match
    /// must begin at or after the start of the class run ending at the
    /// literal, because a start any earlier would have to match the non-class
    /// byte that breaks the run.
    ///
    /// Only set when the run is the very start of every match (nothing of
    /// non-zero width precedes it on the spine). With a prefix such as the
    /// opening quote in `` `[a-z]+` ``, the match begins *before* the run, and
    /// backing off to the run's start would skip the real match start.
    pub run_class: Option<u16>,
}

/// The search-time form of a required literal: distances are signed, so a
/// literal that must sit *before* the match start (a leading look-behind) is
/// one more case of the same filter. Match start `s` and occurrence `q`
/// satisfy `q - max_dist <= s <= q - min_dist`.
#[derive(Clone, Debug)]
pub struct ReqScan {
    pub bytes: Vec<u8>,
    pub min_dist: isize,
    pub max_dist: Option<isize>,
    pub run_class: Option<u16>,
    /// Match `bytes` (stored lower-case) ignoring ASCII case.
    pub icase: bool,
    /// Not a literal at all: candidates are positions whose byte the lead
    /// set admits and whose next byte the second set admits (a literal
    /// alternation). It rides this slot so programs without it pay nothing.
    pub pair: Option<(super::opcode::Lead, [u64; 4])>,
}

impl ReqScan {
    pub fn from_req(r: &ReqLit) -> Self {
        Self {
            bytes: r.bytes.clone(),
            min_dist: r.min_dist as isize,
            max_dist: r.max_dist.map(|d| d as isize),
            run_class: r.run_class,
            icase: false,
            pair: None,
        }
    }

    /// A literal found by [`required_literal_icase`].
    pub fn from_icase(r: &ReqLit) -> Self {
        Self {
            icase: true,
            ..Self::from_req(r)
        }
    }

    /// Every match starts exactly where `bytes` ends.
    pub fn behind(bytes: Vec<u8>) -> Self {
        let d = -(bytes.len() as isize);
        Self {
            bytes,
            min_dist: d,
            max_dist: Some(d),
            run_class: None,
            icase: false,
            pair: None,
        }
    }

    /// A first-byte set paired with a second-byte set. `max_dist` is unset so
    /// nothing mistakes it for a literal at the match start.
    pub fn pair(lead: super::opcode::Lead, second: [u64; 4]) -> Self {
        Self {
            bytes: Vec::new(),
            min_dist: 0,
            max_dist: None,
            run_class: None,
            icase: false,
            pair: Some((lead, second)),
        }
    }
}

/// Width contributed by one instruction span, in bytes.
#[derive(Clone, Copy)]
struct Dist {
    min: u32,
    max: Option<u32>,
}

impl Dist {
    fn zero() -> Self {
        Self {
            min: 0,
            max: Some(0),
        }
    }
    fn add(self, min: u32, max: Option<u32>) -> Self {
        Self {
            min: self.min.saturating_add(min),
            max: match (self.max, max) {
                (Some(a), Some(b)) => Some(a.saturating_add(b)),
                _ => None,
            },
        }
    }
}

/// Is `b` a possible first byte of this class, over ASCII only?
///
/// Conservative: `true` whenever the class could reach non-ASCII, so a
/// multi-byte member can never be mistaken for a run-breaking byte.
fn class_admits_byte(prog: &Program, class_pc: usize, b: u8) -> bool {
    match prog.class_plans.get(class_pc).copied().flatten() {
        Some(plan) => {
            if b >= 0x80 {
                return true;
            }
            plan.hit(u32::from(b))
        }
        None => true,
    }
}

fn class_of(prog: &Program, pc: usize) -> Option<&CharClass> {
    match prog.insts.get(pc) {
        Some(Inst::Class { class }) => Some(class),
        _ => None,
    }
}

/// Find a byte sequence that every match must contain.
///
/// Walks only the program's unconditional spine: it stops at any `Split`, and
/// steps over repetitions rather than into them, so anything it returns is on
/// every path by construction.
pub fn required_literal(prog: &Program, ascii_ok: bool, options: Options) -> Option<ReqLit> {
    walk_required(prog, ascii_ok, options, false)
}

/// Like [`required_literal`], but for literals matched case-insensitively:
/// the result's bytes are lower-case and must be found ignoring ASCII case.
///
/// That is exact for every ASCII letter but `k`, which U+212A KELVIN SIGN
/// also folds to (the `only_kelvin_folds_into_ascii` test pins this), so
/// literals are split around `k` and only the pieces are candidates. Only
/// bounded distances are used.
pub fn required_literal_icase(prog: &Program, ascii_ok: bool, options: Options) -> Option<ReqLit> {
    walk_required(prog, ascii_ok, options, true)
}

/// Offer each `k`-free piece of a case-insensitive literal, at its distance.
fn consider_icase(best: &mut Option<ReqLit>, bytes: &[u8], dist: Dist, prog: &Program) {
    let mut off = 0u32;
    for piece in bytes.split(|b| b.eq_ignore_ascii_case(&b'k')) {
        if !piece.is_empty() {
            let lower: Vec<u8> = piece.iter().map(|b| b.to_ascii_lowercase()).collect();
            consider(best, &lower, dist.add(off, Some(off)), None, prog);
        }
        off += piece.len() as u32 + 1;
    }
}

fn walk_required(prog: &Program, ascii_ok: bool, options: Options, icase_mode: bool) -> Option<ReqLit> {
    if !ascii_ok {
        return None;
    }
    let mut cur = options;
    let mut opt_stack: Vec<Options> = Vec::new();
    let mut best: Option<ReqLit> = None;
    let mut dist = Dist::zero();
    let mut pc = 0usize;
    let mut fuel = 4096u32;
    // pc of an unbounded simple-class repeat seen immediately before the
    // current position, if any.
    let mut pending_run: Option<u16> = None;

    loop {
        if fuel == 0 {
            break;
        }
        fuel -= 1;
        let inst = match prog.insts.get(pc) {
            Some(i) => i,
            None => break,
        };
        match inst {
            Inst::Nop
            | Inst::Save(_)
            | Inst::Keep
            | Inst::Assert(_)
            | Inst::Callout { .. } => pc += 1,
            // A literal is only a byte filter while matching is case
            // sensitive, so track the options in force.
            Inst::PushOptions(set, clear) => {
                opt_stack.push(cur);
                cur = cur.union(*set).difference(*clear);
                pc += 1;
            }
            Inst::PopOptions => {
                if let Some(o) = opt_stack.pop() {
                    cur = o;
                }
                pc += 1;
            }
            Inst::Jump(j) => {
                let j = *j as usize;
                if j <= pc {
                    break;
                }
                pc = j;
            }
            // An atomic group is on every path, and its body ends with a
            // jump back to the spine, so simply walk into it.
            Inst::Atomic { body, .. } => pc = *body as usize,
            Inst::Look {
                body,
                after,
                behind,
                negative,
            } => {
                // A positive look-ahead asserts its body at exactly this
                // position, so its literal is required too -- and being
                // zero-width, it leaves any preceding class run intact.
                if !icase_mode && !*behind && !*negative && !cur.contains(Options::IGNORECASE) {
                    match prog.insts.get(*body as usize) {
                        Some(Inst::Char(c)) if *c <= 0x7F => {
                            consider(&mut best, &[*c as u8], dist, pending_run, prog);
                        }
                        Some(Inst::Literal(v)) if v.iter().all(|c| *c <= 0x7F) => {
                            let bytes: Vec<u8> = v.iter().map(|c| *c as u8).collect();
                            consider(&mut best, &bytes, dist, pending_run, prog);
                        }
                        _ => {}
                    }
                }
                pc = *after as usize;
            }
            Inst::Char(c) => {
                if *c > 0x7F {
                    break;
                }
                let bytes = alloc::vec![*c as u8];
                match (icase_mode, cur.contains(Options::IGNORECASE)) {
                    (false, false) => consider(&mut best, &bytes, dist, pending_run, prog),
                    (true, true) => consider_icase(&mut best, &bytes, dist, prog),
                    _ => {}
                }
                dist = dist.add(1, Some(1));
                pending_run = None;
                pc += 1;
            }
            Inst::Literal(v) => {
                if v.iter().any(|c| *c > 0x7F) {
                    break;
                }
                let bytes: Vec<u8> = v.iter().map(|c| *c as u8).collect();
                let n = bytes.len() as u32;
                match (icase_mode, cur.contains(Options::IGNORECASE)) {
                    (false, false) => consider(&mut best, &bytes, dist, pending_run, prog),
                    (true, true) => consider_icase(&mut best, &bytes, dist, prog),
                    _ => {}
                }
                dist = dist.add(n, Some(n));
                pending_run = None;
                pc += 1;
            }
            Inst::Class { .. } | Inst::Any { .. } | Inst::SuperAny | Inst::TextSegment => {
                dist = dist.add(1, None);
                pending_run = None;
                pc += 1;
            }
            Inst::GeneralNewline => {
                dist = dist.add(1, None);
                pending_run = None;
                pc += 1;
            }
            Inst::Repeat {
                body,
                after,
                min,
                max,
                ..
            } => {
                let (body, after) = (*body as usize, *after as usize);
                let (rmin, rmax) = (*min, *max);
                let pre_dist_max_zero = dist.max == Some(0);
                // Only a single-instruction body has a width we can model.
                let unit = match prog.insts.get(body) {
                    Some(Inst::Char(_)) | Some(Inst::Class { .. }) => Some(1u32),
                    Some(Inst::Literal(v)) => Some(v.len() as u32),
                    _ => None,
                };
                match unit {
                    Some(w) => {
                        dist = dist.add(
                            rmin.saturating_mul(w),
                            rmax.map(|m| m.saturating_mul(w)),
                        );
                    }
                    None => {
                        dist = dist.add(rmin, None);
                    }
                }
                // Remember an unbounded class run so the literal after it can
                // use the backward-extend trick -- but only when the run starts
                // every match: `pre_dist` is the width before this repeat, and
                // any prefix there means the match begins before the run.
                pending_run = if pre_dist_max_zero && rmax.is_none() && rmin >= 1 && matches!(prog.insts.get(body), Some(Inst::Class { .. })) {
                    Some(body as u16)
                } else {
                    None
                };
                pc = after;
            }
            // Anything else could match arbitrary text or diverge.
            _ => break,
        }
    }
    best
}

fn consider(
    best: &mut Option<ReqLit>,
    bytes: &[u8],
    dist: Dist,
    pending_run: Option<u16>,
    prog: &Program,
) {
    if bytes.is_empty() {
        return;
    }
    // A run-anchored literal is only usable when its first byte breaks the run.
    let run_class = pending_run.filter(|pc| !class_admits_byte(prog, *pc as usize, bytes[0]));
    // Unbounded distance is only usable with the backward-extend trick.
    if dist.max.is_none() && run_class.is_none() {
        return;
    }
    let cand = ReqLit {
        bytes: bytes.to_vec(),
        min_dist: dist.min,
        max_dist: dist.max,
        run_class,
    };
    // Prefer a longer literal (rarer), then one anchored to a run, then one
    // at a bounded distance.
    let better = match best {
        None => true,
        Some(b) => {
            (cand.bytes.len(), cand.run_class.is_some(), cand.max_dist.is_some())
                > (b.bytes.len(), b.run_class.is_some(), b.max_dist.is_some())
        }
    };
    if better {
        *best = Some(cand);
    }
}

const LO: u64 = 0x0101_0101_0101_0101;
const HI: u64 = 0x8080_8080_8080_8080;

/// Offset of the first `n` in `h`.
///
/// Eight bytes per step in a `u64` (SWAR), in safe code, so wasm32 and every
/// native target get it. `iter().position` is NOT vectorized by LLVM: an
/// early-exit loop compiles to one compare-and-branch per byte (checked on
/// rustc 1.100, x86-64 and wasm32).
///
/// The zero-byte test `(v - LO) & !v & HI` can flag false positives only
/// *above* a true zero (borrow propagation), so its lowest flag is exact.
#[inline]
pub fn memchr(n: u8, h: &[u8]) -> Option<usize> {
    let splat = LO.wrapping_mul(u64::from(n));
    let mut chunks = h.chunks_exact(8);
    let mut i = 0usize;
    for c in &mut chunks {
        let v = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]) ^ splat;
        let z = v.wrapping_sub(LO) & !v & HI;
        if z != 0 {
            return Some(i + (z.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    chunks.remainder().iter().position(|&b| b == n).map(|p| i + p)
}

/// Offset of the first byte `b` in `h` with `b | 0x20 == lower`, for an
/// ASCII lower-case letter `lower`: that is, `lower` or its upper case.
/// [`memchr`] with every byte's bit 5 set first.
#[inline]
pub fn memchr_fold(lower: u8, h: &[u8]) -> Option<usize> {
    debug_assert!(lower.is_ascii_lowercase());
    let splat = LO.wrapping_mul(u64::from(lower));
    let bit5 = LO.wrapping_mul(0x20);
    let mut chunks = h.chunks_exact(8);
    let mut i = 0usize;
    for c in &mut chunks {
        let v = (u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]) | bit5) ^ splat;
        let z = v.wrapping_sub(LO) & !v & HI;
        if z != 0 {
            return Some(i + (z.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    chunks.remainder().iter().position(|&b| b | 0x20 == lower).map(|p| i + p)
}

/// A byte set as up to four ASCII ranges, plus optionally all of
/// `0x80..=0xFF`, in the constants [`LeadRanges::find`] adds per byte.
#[derive(Clone, Copy, Debug)]
pub struct LeadRanges {
    /// `splat(128 - lo)`: bit 7 of `x7 + this` is set iff `x7 >= lo`.
    ge_lo: [u64; 4],
    /// `splat(127 - hi)`: bit 7 of `x7 + this` is set iff `x7 > hi`.
    gt_hi: [u64; 4],
    n: usize,
    high: bool,
}

impl LeadRanges {
    /// The range form of `set` (256 bits), if it has one.
    pub fn of(set: &[u64; 4]) -> Option<Self> {
        let high = match (set[2], set[3]) {
            (0, 0) => false,
            (u64::MAX, u64::MAX) => true,
            _ => return None,
        };
        let has = |b: u32| set[(b >> 6) as usize] & (1u64 << (b & 63)) != 0;
        let mut r = Self {
            ge_lo: [0; 4],
            gt_hi: [0; 4],
            n: 0,
            high,
        };
        let mut b = 0u32;
        while b < 0x80 {
            if !has(b) {
                b += 1;
                continue;
            }
            let lo = b;
            while b < 0x80 && has(b) {
                b += 1;
            }
            if r.n == 4 {
                return None;
            }
            r.ge_lo[r.n] = LO.wrapping_mul(u64::from(128 - lo));
            r.gt_hi[r.n] = LO.wrapping_mul(u64::from(127 - (b - 1)));
            r.n += 1;
        }
        Some(r)
    }

    /// Offset of the first byte of `h` in the set. Each byte's flag is
    /// computed without carries between bytes (the largest sum is 255), so
    /// the lowest flag is exact.
    #[inline]
    pub fn find(&self, h: &[u8]) -> Option<usize> {
        let mut chunks = h.chunks_exact(8);
        let mut i = 0usize;
        for c in &mut chunks {
            let x = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
            let x7 = x & !HI;
            let mut hit = 0u64;
            for k in 0..self.n {
                hit |= x7.wrapping_add(self.ge_lo[k]) & !x7.wrapping_add(self.gt_hi[k]);
            }
            // Range flags count only for ASCII bytes; non-ASCII ones are in
            // or out wholesale.
            let mut z = hit & !x & HI;
            if self.high {
                z |= x & HI;
            }
            if z != 0 {
                return Some(i + (z.trailing_zeros() / 8) as usize);
            }
            i += 8;
        }
        chunks.remainder().iter().position(|&b| self.contains(b)).map(|p| i + p)
    }

    fn contains(&self, b: u8) -> bool {
        if b >= 0x80 {
            return self.high;
        }
        let x = u64::from(b);
        (0..self.n).any(|k| (x + (self.ge_lo[k] & 0xFF)) & 0x80 != 0 && (x + (self.gt_hi[k] & 0xFF)) & 0x80 == 0)
    }
}

/// Offset of `needle` in `hay`, or `None`.
///
/// Two-phase: scan for the first byte with [`memchr`], then compare.
#[inline]
pub fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    let first = needle[0];
    if needle.len() == 1 {
        return memchr(first, hay);
    }
    let last = hay.len() - needle.len();
    let mut i = 0usize;
    while i <= last {
        match memchr(first, &hay[i..=last]) {
            Some(off) => {
                let p = i + off;
                if &hay[p..p + needle.len()] == needle {
                    return Some(p);
                }
                i = p + 1;
            }
            None => return None,
        }
    }
    None
}

/// Offset of `needle` (lower-case) in `hay`, ignoring ASCII case.
///
/// Kept out of line: inlined into the search loop it cost case-sensitive
/// patterns 335,247 wasm instructions on the markdown workload.
#[inline(never)]
pub fn find_bytes_icase(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    let first = needle[0];
    let alpha = first.is_ascii_lowercase();
    let last = hay.len() - needle.len();
    let mut i = 0usize;
    while i <= last {
        let off = if alpha {
            // Setting bit 5 maps only `A..=Z` onto `a..=z` among bytes that
            // could equal a lower-case letter.
            memchr_fold(first, &hay[i..=last])
        } else {
            memchr(first, &hay[i..=last])
        }?;
        let p = i + off;
        if hay[p..p + needle.len()].eq_ignore_ascii_case(needle) {
            return Some(p);
        }
        i = p + 1;
    }
    None
}

/// Start of the maximal run of `class` ending at `at`, never before `floor`.
pub fn class_run_start(
    prog: &Program,
    class_pc: usize,
    hay: &[u8],
    floor: usize,
    at: usize,
) -> usize {
    if class_of(prog, class_pc).is_none() {
        return floor;
    }
    // Look the bitmap up once, not per byte. Without one every byte is
    // admitted (as `class_admits_byte` does), so the run reaches `floor`.
    let plan = match prog.class_plans.get(class_pc).copied().flatten() {
        Some(p) => p,
        None => return floor,
    };
    let mut s = at;
    while s > floor {
        let b = hay[s - 1];
        // Non-ASCII bytes are conservatively members, as in
        // `class_admits_byte`.
        if b < 0x80 && !plan.hit(u32::from(b)) {
            break;
        }
        s -= 1;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn memchr_matches_scalar() {
        let mut seed = 0x2545_f491_4f6c_dd1d;
        for _ in 0..20_000 {
            let len = (rng(&mut seed) % 40) as usize;
            // Small alphabets so hits, misses and repeats all occur, plus
            // 0x00/0x80/0xFF edges for the borrow logic.
            let alpha = [b'a', b'b', 0x00, 0x80, 0xFF, 0x7F, 0x01];
            let h: Vec<u8> = (0..len).map(|_| alpha[(rng(&mut seed) % 7) as usize]).collect();
            for &n in &alpha {
                assert_eq!(memchr(n, &h), h.iter().position(|&b| b == n), "{n:#x} in {h:?}");
            }
        }
    }

    #[test]
    fn lead_ranges_match_set() {
        let mut seed = 0x1234_5678_9abc_def1;
        // Sets with 1..=4 ASCII ranges (or more, which must be refused),
        // with and without the non-ASCII half.
        for _ in 0..3_000 {
            let mut set = [0u64; 4];
            for _ in 0..(1 + rng(&mut seed) % 5) {
                let lo = (rng(&mut seed) % 128) as u32;
                let hi = (lo + (rng(&mut seed) % 12) as u32).min(127);
                for b in lo..=hi {
                    set[(b >> 6) as usize] |= 1 << (b & 63);
                }
            }
            if rng(&mut seed) % 2 == 0 {
                set[2] = u64::MAX;
                set[3] = u64::MAX;
            }
            let has = |b: u8| set[(b >> 6) as usize] & (1u64 << (b & 63)) != 0;
            let Some(r) = LeadRanges::of(&set) else { continue };
            for _ in 0..20 {
                let len = (rng(&mut seed) % 40) as usize;
                let h: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
                assert_eq!(r.find(&h), h.iter().position(|&b| has(b)), "{set:x?} {h:?}");
            }
        }
    }

    #[test]
    fn memchr_fold_matches_scalar() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..20_000 {
            let len = (rng(&mut seed) % 40) as usize;
            // Includes bytes that differ from a letter only in bit 5 or 7.
            let alpha = [b'a', b'A', b'q', b'Q', b'@', b'`', 0xC1, 0xE1, 0x00, 0xFF];
            let h: Vec<u8> = (0..len).map(|_| alpha[(rng(&mut seed) % 10) as usize]).collect();
            for &n in b"aqz" {
                assert_eq!(memchr_fold(n, &h), h.iter().position(|&b| b | 0x20 == n), "{n:#x} in {h:?}");
            }
        }
    }
}
