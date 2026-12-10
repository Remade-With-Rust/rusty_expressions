//! Wasm workload for fuel counting. Exports run_a / run_b returning a match
//! checksum; anchors (calls, matches) are read back via exported getters.
use rusty_expressions::{Encoding, MatchParam, Options, Regex, Syntax};

static mut CALLS: u64 = 0;
static mut MATCHES: u64 = 0;
#[no_mangle] pub extern "C" fn calls() -> u64 { unsafe { CALLS } }
#[no_mangle] pub extern "C" fn matches() -> u64 { unsafe { MATCHES } }

fn prose(target: usize) -> String {
    let unit = concat!(
        "The quick brown fox jumps over the lazy dog. ",
        "Contact ops@example.com or visit https://example.com/docs?id=4821 for details. ",
        "Server 10.0.14.7 responded in 128 ms with status 200 on 2026-08-27. ",
        "Le renard brun rapide saute par-dessus le chien paresseux. ",
        "\u{4e2d}\u{6587}\u{6d4b}\u{8bd5} \u{03b1}\u{03b2}\u{03b3}. "
    );
    let mut s = String::new();
    while s.len() < target { s.push_str(unit); }
    s
}
fn logs(target: usize) -> String {
    let mut s = String::new();
    let mut i = 0u32;
    while s.len() < target {
        s.push_str(&format!(
            "2026-08-27T06:{:02}:{:02}Z INFO  [worker-{}] req id=8a3f2b{:04x} path=/api/v1/users/{} status={} dur={}ms\n",
            i % 60, (i * 7) % 60, i % 8, i, i % 997, if i % 13 == 0 { 500 } else { 200 }, i % 250));
        i += 1;
    }
    s
}
fn markdown(lines: usize) -> Vec<String> {
    let mut v = Vec::new();
    for i in 0..lines {
        v.push(match i % 6 {
            0 => format!("# Heading {i} with `code` and **bold**"),
            1 => format!("Use `strict` mode; see **note {i}** and https://ex.com/p/{i}."),
            2 => format!("- item {i}: call fn_{i}(x) -> Result<u32, E> // comment"),
            3 => format!("Plain prose line number {i} without any markup at all here."),
            4 => format!("> quoted *emph* text and `a`, `b`, `c` spans ({i})"),
            _ => format!("let x{i} = \"str {i}\"; // TODO: fix {i}"),
        });
    }
    v
}

const CASES: &[(&str, u8, bool)] = &[
    ("fox", 0, true), ("[0-9]+", 0, true), (r"\w+", 0, true), ("fox|dog|cat", 0, true),
    ("INFO|WARN|ERROR|DEBUG", 1, true), (r"(?m)^2026", 1, true), (r"(\d{4})-(\d{2})-(\d{2})", 1, true),
    (r"(\w+)=(\w+)", 1, true), (r"(?<k>\w+)=(?<v>\w+)", 1, true), (r"[\w.]+@[\w.]+\.\w+", 0, true),
    (r"https?://[\w./?=&-]+", 0, true), (r"\d+\.\d+\.\d+\.\d+", 0, true), (r"(\w+) \1", 0, false),
    (r"\d+(?= ms)", 0, true), (r"(?<=status=)\d+", 1, true), (r"(?>\w+)=", 1, true),
    (r"\d++ms", 1, true), ("(?i)THE QUICK", 0, true), ("(?i)[a-z]+ing", 0, true),
];
const MD: &[&str] = &[
    "`[^`\n]+`", r"\*\*[^*\n]+\*\*", r"\*[^*\n]+\*", r"https?://[^\s)]+", r"^#+ ", r"^> ",
    r"\b(?:let|fn|use|mut)\b", r"//[^\n]*", "\"[^\"\n]*\"", r"\b\d+\b", r"(?i)todo|fixme",
];

fn find_all(re: &Regex, hay: &[u8], all: bool, p: &MatchParam, ck: &mut u64) {
    let mut at = 0usize;
    loop {
        unsafe { CALLS += 1 };
        match re.search_range_param(hay, at, hay.len(), p) {
            Ok(Some(m)) => {
                let r = m.range();
                unsafe { MATCHES += 1 };
                *ck = ck.wrapping_mul(31).wrapping_add((r.start as u64) << 20 | r.end as u64);
                for g in 1..re.capture_count() {
                    if let Some(gr) = m.get(g) { *ck = ck.wrapping_mul(7).wrapping_add(gr.start as u64 ^ (gr.end as u64) << 8); }
                }
                if !all { break; }
                at = if r.end > r.start { r.end } else { r.end + 1 };
                if at > hay.len() { break; }
            }
            _ => break,
        }
    }
}

#[no_mangle] pub extern "C" fn run_a() -> u64 {
    unsafe { CALLS = 0; MATCHES = 0; }
    let corp = [prose(16 * 1024), logs(16 * 1024)];
    let p = MatchParam::default();
    let mut ck = 0u64;
    for (pat, c, all) in CASES {
        let re = Regex::new(pat.as_bytes(), Options::NONE, Encoding::UTF8, Syntax::ONIGURUMA).unwrap();
        find_all(&re, corp[*c as usize].as_bytes(), *all, &p, &mut ck);
    }
    ck
}
#[no_mangle] pub extern "C" fn run_b() -> u64 {
    unsafe { CALLS = 0; MATCHES = 0; }
    let lines = markdown(600);
    let p = MatchParam::default();
    let res: Vec<Regex> = MD.iter().map(|s| Regex::new(s.as_bytes(), Options::NONE, Encoding::UTF8, Syntax::ONIGURUMA).unwrap()).collect();
    let mut ck = 0u64;
    for l in &lines { for re in &res { find_all(re, l.as_bytes(), true, &p, &mut ck); } }
    ck
}

#[no_mangle] pub extern "C" fn a_cases() -> u32 { CASES.len() as u32 }
#[no_mangle] pub extern "C" fn b_cases() -> u32 { MD.len() as u32 }
static mut CORP: Option<[String; 2]> = None;
static mut LINES: Option<Vec<String>> = None;
#[no_mangle] pub extern "C" fn prep() {
    unsafe { CORP = Some([prose(16 * 1024), logs(16 * 1024)]); LINES = Some(markdown(600)); }
}
#[no_mangle] pub extern "C" fn run_a_case(i: u32) -> u64 {
    let (pat, c, all) = CASES[i as usize];
    let corp = unsafe { (*core::ptr::addr_of!(CORP)).as_ref().unwrap() };
    let re = Regex::new(pat.as_bytes(), Options::NONE, Encoding::UTF8, Syntax::ONIGURUMA).unwrap();
    let mut ck = 0; find_all(&re, corp[c as usize].as_bytes(), all, &MatchParam::default(), &mut ck); ck
}
#[no_mangle] pub extern "C" fn run_b_case(i: u32) -> u64 {
    let lines = unsafe { (*core::ptr::addr_of!(LINES)).as_ref().unwrap() };
    let re = Regex::new(MD[i as usize].as_bytes(), Options::NONE, Encoding::UTF8, Syntax::ONIGURUMA).unwrap();
    let p = MatchParam::default(); let mut ck = 0;
    for l in lines { find_all(&re, l.as_bytes(), true, &p, &mut ck); } ck
}
#[no_mangle] pub extern "C" fn loop_a_case(i: u32, reps: u32) -> u64 {
    prep(); let mut ck = 0u64; for _ in 0..reps { ck = ck.wrapping_add(run_a_case(i)); } ck
}
