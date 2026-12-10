//! Self-differential for every search-side shortcut: `search` (prefilters,
//! required literals, skips) must find exactly what an unfiltered brute-force
//! `find_at` at each position finds, for single searches and find-all walks.

use rusty_expressions::{MatchParam, Options, Regex, Syntax};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const PATS: &[&str] = &[
    // class-run heads
    r"[a-z]+ing", r"(?i)[a-z]+ing", r"\w+=", r"(\w+)=(\w+)", r"[a-z]+X", r"\d+\.\d+",
    r"[a-z]+", r"\w+", r"[0-9]+x", r"[^=]+=", r"[a-z]+[0-9]", r"[a-z]{2,}b", r"[a-z]+(?=b)",
    r"[a-z]+\b", r"[a-z]+$", r"(?m)[a-z]+$", r"[a-z]*b", r"[a-z]+?b", r"(?>[a-z]+)b",
    r"[a-z]++b", r"(\w+) \1", r"([a-z]+)\1", r"[ab]+ba", r"[a-c]+c", r"(?i)[a-c]+C",
    // word-boundary heads (eligible and refused)
    r"\b[a-z]+ing", r"\b\d+\b", r"\b(\w+) \1", r"\b\w+=", r"\b[a-z]*x", r"\b[a-z.]+x",
    r"\b[a-c]+\b", r"\b(?i)[a-c]+C", r"\b\w+(?<=b)", r"\b[0-9]+x",
    // lookbehind
    r"(?<=ab)c", r"(?<=ab)\w+", r"(?<=x=)\d+", r"(?<!a)b", r"(?<=a|bc)d", r"(?<=\d)x",
    r"(?<=ab)", r"(?<=a)(?<=ba)c", r"(?<=ab)c|d", r"(?<=AB)c", r"(?i)(?<=ab)c", r"(?<=a(?i)b)c",
    // case-insensitive literals
    r"(?i)abc", r"(?i)ab", r"(?i)a", r"(?i)ab\d", r"(?i)xY+z", r"a(?i)bc", r"(?i)ba",
    r"(?i:ab)c", r"(?i)\x{e9}a", r"(?i)ss", r"(?i)k", r"(?i)akb", r"(?i)xk", r"(?i)kab", r"(?i)ab@c", r"(?i)@ab",
    // literal alternations
    r"ab|cd", r"fox|dog|cat", r"a|b|c", r"ab|a", r"abc|abd|b", r"(?:ab|cd)e", r"ab|cd|",
    r"x|yz|zzz|w", r"(ab|cd)+", r"\bab|cd\b", r"(?m)^ab|cd", r"ab|\d+",
    // misc anchors / delimiters
    r"`[a-z]+`", r"\*\*[^*\n]+\*\*", r"^ab", r"(?m)^\w+", r"\bab\b", r"a.*b",
    // one character then a class: the two-byte filter
    r"\*[^*\n]+\*", r"`[^`\n]+`", r"a[^a]", r"a[bc]+", r"(?i)a[b-c]+", r"(?i)k[a-b]+", r"x\w+",
    r"a[^\x{e9}]+", r"(?m)^a[b-c]+", r"\ba[b-c]+",
];

const ALPHA: &[&str] = &[
    "abcing ", "ab=cd ", "aAbBcC", "ab", "abX0 ", "x=12 ", "\u{e9}a\u{c9}A", "sS\u{df}k\u{212a}",
    "fodgxacto ", "abcd\n", "`ab*", "a b\n", "0123.x",
];

fn brute_at(re: &Regex, hay: &[u8], from: usize) -> Option<std::ops::Range<usize>> {
    (from..=hay.len())
        .find_map(|i| re.find_at(hay, i).unwrap())
        .map(|m| m.range())
}

#[test]
fn search_agrees_with_brute_force() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let p = MatchParam::default();
    let mut checked = 0u64;
    for pat in PATS {
        let re = Regex::new_str(pat, Options::NONE, Syntax::ONIGURUMA)
            .unwrap_or_else(|e| panic!("compile {pat:?}: {e}"));
        for _ in 0..250 {
            let alpha: Vec<char> = ALPHA[rng.below(ALPHA.len())].chars().collect();
            let len = rng.below(24);
            let s: String = (0..len).map(|_| alpha[rng.below(alpha.len())]).collect();
            let hay = s.as_bytes();
            // Start positions on char boundaries only.
            let mut at = 0usize;
            loop {
                let got = re.search_range_param(hay, at, hay.len(), &p).unwrap().map(|m| m.range());
                let want = brute_at(&re, hay, at);
                assert_eq!(got, want, "pattern {pat:?} hay {s:?} from {at}");
                checked += 1;
                match got {
                    Some(r) => {
                        let mut n = if r.end > r.start { r.end } else { r.end + 1 };
                        while n < hay.len() && !s.is_char_boundary(n) {
                            n += 1;
                        }
                        if n > hay.len() {
                            break;
                        }
                        at = n;
                    }
                    None => break,
                }
            }
        }
    }
    assert!(checked > 10_000, "checked {checked}");
}

/// The ASCII case-insensitive shortcuts (literal filter, literal compare)
/// assume the only non-ASCII character whose single-character lowercase is
/// ASCII is U+212A KELVIN SIGN (-> `k`), mirroring the engine's `fold_cp`.
/// A Unicode table update that breaks this must break this test first.
#[test]
fn only_kelvin_folds_into_ascii() {
    let mut found = Vec::new();
    for cp in 0x80..=0x10FFFFu32 {
        let Some(c) = char::from_u32(cp) else { continue };
        let mut it = c.to_lowercase();
        if let (Some(one), None) = (it.next(), it.next()) {
            if (one as u32) < 0x80 {
                found.push((cp, one));
            }
        }
    }
    assert_eq!(found, vec![(0x212A, 'k')]);
}
