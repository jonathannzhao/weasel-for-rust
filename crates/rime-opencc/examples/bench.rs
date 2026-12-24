// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Load and per-call timings on the librime 1.19 data set. Every figure is the best of several
//! rounds because the machine is shared.
use rime_opencc::Opencc;
use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

const WORDS: usize = 50_000;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/shared19/opencc");
    let flat_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rime-opencc/flat");
    std::fs::create_dir_all(&flat_dir).unwrap();
    let names = ["t2s", "t2tw", "t2hk", "s2t", "s2tw", "s2twp", "tw2sp"];

    for name in names {
        let json = dir.join(format!("{name}.json"));
        let flat = flat_dir.join(format!("{name}.flat"));
        Opencc::load(&json).unwrap().save_flat(&flat).unwrap();
        let time = |f: &dyn Fn() -> Opencc| {
            let mut t: Vec<f64> = (0..15)
                .map(|_| {
                    let start = Instant::now();
                    let o = black_box(f());
                    let ms = start.elapsed().as_secs_f64() * 1e3;
                    drop(o);
                    ms
                })
                .collect();
            t.sort_by(f64::total_cmp);
            (t[7], t[0])
        };
        let built = time(&|| Opencc::load(&json).unwrap());
        let mapped = time(&|| Opencc::load_flat(&flat).unwrap());
        println!(
            "load {name:6} from json: median {:.2} ms min {:.2} ms | load_flat: median {:.2} ms min {:.2} ms ({} KiB)",
            built.0,
            built.1,
            mapped.0,
            mapped.1,
            std::fs::metadata(&flat).unwrap().len() / 1024
        );
    }

    let entries = |f: &str| rime_opencc::dictionary_entries("ocd2", &dir.join(f)).unwrap();
    let chars: Vec<char> = ["STCharacters.ocd2", "TSCharacters.ocd2"]
        .iter()
        .flat_map(|f| entries(f))
        .filter_map(|(k, _)| k.chars().next())
        .collect();
    let pair = |a: char, b: char| [a, b].iter().collect::<String>();
    // Hangul syllables occur in no dictionary.
    let hangul = |i: usize| char::from_u32(0xAC00 + (i % 11000) as u32).unwrap();
    let inert: Vec<String> = (0..WORDS).map(|i| pair(hangul(i), hangul(i * 7919))).collect();
    // Common Han characters that no script conversion touches.
    let common: Vec<char> = "我你他她的是不在有人中大上下和地到出就分成会可主发年动同工也能过子说产种面而方后多定行学法所民得经十三之进着等部度家电力里如水化高自二理起小物现实量都两体制机当使点从业本去把性好应开它合还因由其些然前外天政四日那社义事平形相全表间样与关各重新线内数正心反你明看原又么利比或但质气第向道命此变条只没结解问意建月公无系军很情者最立代想已通并提直题党程展五果料象员革位入常文总次品式活设及管特件长求老头基资边流路级少图山统接知较将组见计别她手角期根论运农指几九区强放决西被干做必战先回则任取据处队南给色光门即保治北造百规热领七海口东导器压志世金增争济阶油思术极交受联什认六共权收证改清己美再采转更单风切打白教速花带安场身车例真务具万每目至达走积示议声报斗完类八离华名确才科张信马节话米整空元况今集温传土许步群广石记需段研界拉林律叫且究观越织装影算低持音众书布复容儿须际商非验连断深难近矿千周委素技备半办青省列习响约支般史感劳便团往酸历市克何除消构府称太准精值号率族维划选标写存候毛亲快效斯院查江型眼王按格养易置派层片始却专状育厂京识适属圆包火住调满县局照参红细引听该铁价严".chars().collect();
    let common_words: Vec<String> = (0..WORDS).map(|i| pair(common[i % common.len()], common[(i * 7919 + i / common.len()) % common.len()])).collect();
    let random: Vec<String> = (0..WORDS).map(|i| pair(chars[i % 997], chars[(i * 7919 + i / 997) % chars.len()])).collect();
    // Real phrases of the simplified and traditional dictionaries: the case the table cannot
    // answer.
    let phrases: Vec<String> = ["STPhrases.ocd2", "TSPhrases.ocd2"]
        .iter()
        .flat_map(|f| entries(f))
        .map(|(k, _)| k)
        .filter(|k| k.chars().count() == 2)
        .collect();

    // What actually gets typed with this data: the two-character words of the public
    // luna_pinyin dictionary, which is in traditional characters.
    let luna: Vec<String> = std::fs::read_to_string(dir.join("../luna_pinyin.dict.yaml"))
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(w, _)| w.to_owned())
        .filter(|w| w.chars().count() == 2)
        .collect();

    // Each call on its own for words no dictionary touches.
    let o = Opencc::load(&dir.join("s2t.json")).unwrap();
    let best = |f: &dyn Fn(&str)| {
        (0..9)
            .map(|_| {
                let start = Instant::now();
                inert.iter().for_each(|w| f(black_box(w)));
                start.elapsed().as_nanos() as f64 / inert.len() as f64
            })
            .fold(f64::MAX, f64::min)
    };
    println!(
        "s2t    unchanged inert 2-char, one call: convert_word {:.1} ns, convert_text {:.1} ns",
        best(&|w| drop(black_box(o.convert_word(w)))),
        best(&|w| drop(black_box(o.convert_text(w))))
    );

    for (label, words) in [
        ("luna_pinyin words", &luna),
        ("unchanged, inert characters", &inert),
        ("common-character pairs", &common_words),
        ("random convertible pairs", &random),
        ("dictionary phrases", &phrases),
    ] {
        for name in names {
            let o = Opencc::load(&dir.join(format!("{name}.json"))).unwrap();
            let best = (0..9)
                .map(|_| {
                    let start = Instant::now();
                    words.iter().for_each(|w| simplify(&o, black_box(w)));
                    start.elapsed().as_nanos() as f64 / words.len() as f64
                })
                .fold(f64::MAX, f64::min);
            let changed = words.iter().filter(|w| o.convert_text(w).is_some()).count();
            println!(
                "{name:6} first-time 2-char, {label}: {best:.1} ns ({} words, {:.0}% change)",
                words.len(),
                100.0 * changed as f64 / words.len() as f64
            );
        }
    }
}

/// What the simplifier filter does per candidate.
fn simplify(o: &Opencc, w: &str) {
    match o.convert_word(w) {
        Some(forms) => drop(black_box(forms)),
        None => drop(black_box(o.convert_text(w))),
    }
}
