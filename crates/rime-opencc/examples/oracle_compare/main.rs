// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Converts candidates with the official librime `simplifier` filter and with this crate, and
//! compares the two lists. Everything is generated inside the build target directory; no user
//! data is read.
//!
//! Two schemas: `occ` is a table translator whose dictionary holds every OpenCC key and value
//! plus random concatenations of them; `lp` is luna_pinyin.
mod api;

use api::*;
use rime_opencc::Opencc;
use std::collections::HashSet;
use std::ffi::CString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const PER_CODE: usize = 10;

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn words(opencc_dir: &Path) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut add = |w: String| {
        let bad = w.is_empty() || w.trim() != w || w.starts_with('#') || w.contains(['\t', '\r', '\n']);
        if !bad && seen.insert(w.clone()) {
            out.push(w);
        }
    };
    let mut files: Vec<_> = std::fs::read_dir(opencc_dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    let mut pool = Vec::new();
    let mut phrases = Vec::new();
    for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "ocd2")) {
        for (k, v) in rime_opencc::dictionary_entries("ocd2", f).unwrap() {
            for w in std::iter::once(k).chain(v) {
                for c in w.chars() {
                    pool.push(c);
                }
                if w.chars().count() > 1 {
                    phrases.push(w.clone());
                }
                add(w);
            }
        }
    }
    pool.sort();
    pool.dedup();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let extra = ["a", "Z9", " ", "，", "。", "⿰", "⿱", "⿲", "⿾", "𠮷", "😀", "丽", "里", "干", "发"];
    for _ in 0..30_000 {
        let mut s = String::new();
        for _ in 0..2 + rng.below(6) {
            match rng.below(10) {
                0..=4 => s.push(pool[rng.below(pool.len())]),
                5..=7 => s.push_str(&phrases[rng.below(phrases.len())]),
                // Truncated phrases exercise partial matches.
                8 => s.extend(phrases[rng.below(phrases.len())].chars().take(2)),
                _ => s.push_str(extra[rng.below(extra.len())]),
            }
        }
        add(s);
    }
    out
}

fn code(mut i: usize) -> String {
    let mut s = [b'a'; 4];
    for c in s.iter_mut().rev() {
        *c = b'a' + (i % 26) as u8;
        i /= 26;
    }
    String::from_utf8(s.to_vec()).unwrap()
}

fn luna_inputs() -> Vec<String> {
    let syl = "a ai an ao ba bai ban bao bei ben bi bian biao bie bing bu cai can cao ce chang chao che chen cheng chi chong chu chuan chun ci cong cun da dai dan dang dao de deng di dian diao die ding dong dou du duan dui duo e er fa fan fang fei fen feng fu gai gan gang gao ge gei gen geng gong gou gu gua guan guang gui guo hai han hao he hei hen hong hou hu hua huan huang hui huo ji jia jian jiang jiao jie jin jing jiu ju juan jue jun kai kan ke kong kou ku kuai kuan la lai lan lao le lei leng li lian liang liao lie lin ling liu long lou lu lv luan lun luo ma mai man mang mao mei men meng mi mian miao min ming mo mu na nai nan nao ne nei neng ni nian niang niao nie nin ning niu nong nu nv pai pan pang pao pei pen peng pi pian piao pin ping po pu qi qia qian qiang qiao qie qin qing qiu qu quan que qun ran rang re ren ri rong rou ru ruan ruo sai san se sha shan shang shao she shen sheng shi shou shu shua shuai shuang shui shun shuo si song su suan sui sun suo ta tai tan tang tao te teng ti tian tiao tie ting tong tou tu tuan tui tun tuo wa wai wan wang wei wen wo wu xi xia xian xiang xiao xie xin xing xiong xiu xu xuan xue xun ya yan yang yao ye yi yin ying yong you yu yuan yue yun za zai zan zang zao ze zen zeng zha zhan zhang zhao zhe zhen zheng zhi zhong zhou zhu zhua zhuan zhuang zhui zhun zhuo zi zong zou zu zuan zui zun zuo";
    let syl: Vec<&str> = syl.split_whitespace().collect();
    let mut rng = Rng(12345);
    let mut out: Vec<String> = syl.iter().map(|s| s.to_string()).collect();
    for n in [2, 3, 6] {
        for _ in 0..if n == 2 { 2500 } else { 500 } {
            out.push((0..n).map(|_| syl[rng.below(syl.len())]).collect());
        }
    }
    out
}

fn schema(id: &str, translator: &str, dictionary: &str, configs: &[String]) -> String {
    let mut s = format!(
        "schema:\n  schema_id: {id}\n  name: {id}\n  version: '1'\n\
         engine:\n  processors: [speller, express_editor]\n  segmentors: [abc_segmentor, fallback_segmentor]\n  translators: [{translator}]\n  filters:\n"
    );
    for i in 0..configs.len() {
        writeln!(s, "    - simplifier@s{i}").unwrap();
    }
    writeln!(s, "speller:\n  alphabet: abcdefghijklmnopqrstuvwxyz").unwrap();
    writeln!(
        s,
        "translator:\n  dictionary: {dictionary}\n  enable_user_dict: false\n  enable_completion: false\n  enable_sentence: {}",
        translator == "script_translator"
    )
    .unwrap();
    for (i, c) in configs.iter().enumerate() {
        writeln!(s, "s{i}:\n  option_name: o{i}\n  opencc_config: {c}").unwrap();
    }
    s
}

fn candidates(e: &Engine, sid: SessionId, input: &str, max: usize) -> Vec<String> {
    let api = e.api;
    (api.clear_composition)(sid);
    let input = CString::new(input).unwrap();
    (api.set_input)(sid, input.as_ptr());
    let mut it: ListIterator = unsafe { std::mem::zeroed() };
    let mut out = Vec::new();
    if (api.candidate_list_begin)(sid, &mut it) != 0 {
        while out.len() < max && (api.candidate_list_next)(&mut it) != 0 {
            out.push(cstr(it.candidate.text));
        }
        (api.candidate_list_end)(&mut it);
    }
    out
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = std::path::absolute(root).unwrap();
    let shared = root.join("testdata/shared19");
    let run = root.join("target/rime-opencc/oracle_run");
    let user: PathBuf = run.join("user");
    let log = run.join("log");
    let _ = std::fs::remove_dir_all(&run);
    std::fs::create_dir_all(&user).unwrap();
    std::fs::create_dir_all(&log).unwrap();

    let opencc_dir = shared.join("opencc");
    let mut configs: Vec<String> = std::fs::read_dir(&opencc_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json"))
        .collect();
    configs.sort();
    let ours: Vec<Opencc> = configs.iter().map(|c| Opencc::load(&opencc_dir.join(c)).unwrap()).collect();

    let words = words(&opencc_dir);
    let mut dict = String::from("---\nname: occ\nversion: '1'\nsort: original\ncolumns: [text, code]\n...\n");
    for (i, w) in words.iter().enumerate() {
        writeln!(dict, "{w}\t{}", code(i / PER_CODE)).unwrap();
    }
    std::fs::write(user.join("occ.dict.yaml"), dict).unwrap();
    std::fs::write(user.join("occ.schema.yaml"), schema("occ", "table_translator", "occ", &configs)).unwrap();
    std::fs::write(user.join("lp.schema.yaml"), schema("lp", "script_translator", "luna_pinyin", &configs)).unwrap();
    std::fs::write(user.join("default.custom.yaml"), "patch:\n  schema_list:\n    - schema: occ\n    - schema: lp\n").unwrap();

    let e = Engine::load(&root.join("oracle/librime-1.19.0-x64/dist/lib/rime.dll"), &shared, &user, &log);
    let api = e.api;
    (api.initialize)(std::ptr::null_mut());
    if (api.start_maintenance)(1) != 0 {
        (api.join_maintenance_thread)();
    }
    println!("librime {}, {} configs, {} table words", e.version(), configs.len(), words.len());

    let table_inputs: Vec<String> = (0..words.len().div_ceil(PER_CODE)).map(code).collect();
    let mut total = (0usize, 0usize, 0usize);
    for (schema, inputs, max) in [("occ", table_inputs, 64), ("lp", luna_inputs(), 30)] {
        let sid = (api.create_session)();
        let id = CString::new(schema).unwrap();
        assert!((api.select_schema)(sid, id.as_ptr()) != 0, "cannot select {schema}");
        let options: Vec<CString> = (0..configs.len()).map(|i| CString::new(format!("o{i}")).unwrap()).collect();
        for o in &options {
            (api.set_option)(sid, o.as_ptr(), 0);
        }
        let source: Vec<Vec<String>> = inputs.iter().map(|i| candidates(&e, sid, i, max)).collect();
        let count: usize = source.iter().map(Vec::len).sum();
        if schema == "occ" {
            assert_eq!(count, words.len(), "the table did not return every word once");
        }
        println!("schema {schema}: {} inputs, {count} source candidates per config", inputs.len());
        for (n, config) in configs.iter().enumerate() {
            (api.set_option)(sid, options[n].as_ptr(), 1);
            let (mut compared, mut changed, mut bad) = (0, 0, 0);
            for (input, src) in inputs.iter().zip(&source) {
                let mut expected = Vec::new();
                let mut origin = Vec::new();
                for s in src {
                    let forms = ours[n].convert_word(s).unwrap_or_else(|| vec![ours[n].convert_text(s).unwrap_or_else(|| s.clone())]);
                    changed += usize::from(forms.len() != 1 || forms[0] != *s);
                    origin.extend(forms.iter().map(|_| s));
                    expected.extend(forms);
                }
                let got = candidates(&e, sid, input, expected.len());
                compared += expected.len();
                if got != expected {
                    bad += 1;
                    if bad <= 3 {
                        let i = got.iter().zip(&expected).position(|(a, b)| a != b).unwrap_or(got.len().min(expected.len()));
                        println!("  MISMATCH {config} source {:?}: official {:?}, ours {:?}", origin.get(i), got.get(i), expected.get(i));
                    }
                }
            }
            (api.set_option)(sid, options[n].as_ptr(), 0);
            println!("  {schema} {config:12} compared {compared:7}  changed {changed:7}  mismatching inputs {bad}");
            total = (total.0 + compared, total.1 + changed, total.2 + bad);
        }
        (api.destroy_session)(sid);
    }
    println!("TOTAL compared {} candidates, {} source words changed, {} mismatching inputs", total.0, total.1, total.2);
    (api.finalize)();
}
