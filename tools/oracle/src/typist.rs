// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Makes up what somebody might type in Pinyin: words and sentences spelled in full or in part,
//! chosen by number or paged through, corrected, taken back.
use std::fmt::Write;

const SYLLABLES: &str = "de shi yi bu wo zai you ren zhe ge le ta zhong da lai shang guo he di dao shuo men wei zi \
na chu ye deng qi jiu nian sheng dong hui neng dui zuo xing fang mian xue xia jing ke guo qian fa \
hou suo min dao jin wen ti ming tian xin kan dian zhi dao ling kai chang shou gong jia ti yong yin wei \
shu ru fa ce shi hai mei zhang li wang yang chen zhao huang zhou wu xu sun hu zhu gao lin he guo ma luo \
liang song zheng xie han tang feng yu deng cao peng zeng xiao tian dong pan yuan cai jiang yu ye cheng \
an ai ao en er ang ou lv nv nue lue jue que xun jun qun quan juan xuan cong song zong nong rong hong \
kuai huai guai shuai chuai zhuai kuan huan guan suan luan nuan kuang huang guang shuang chuang zhuang \
bian pian mian dian tian nian lian jian qian xian biao piao miao diao tiao niao liao jiao qiao xiao bie pie";

pub struct Typist {
    seed: u64,
    syllables: Vec<&'static str>,
}
impl Typist {
    pub fn new(seed: u64) -> Typist {
        Typist { seed: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1, syllables: SYLLABLES.split_whitespace().collect() }
    }
    fn below(&mut self, n: usize) -> usize {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 20) as usize % n
    }
    fn spell(&mut self, out: &mut String) {
        let i = self.below(self.syllables.len());
        let s = self.syllables[i];
        match self.below(12) {
            0 => out.push_str(&s[..1]),
            1 if s.len() > 1 && s.as_bytes()[1] == b'h' => out.push_str(&s[..2]),
            2 => out.push_str(&s[..1 + self.below(s.len())]),
            3 => {
                // a slip of the finger, taken back at once
                out.push_str(s);
                let c = (b'a' + self.below(26) as u8) as char;
                write!(out, "{c}{{BackSpace}}").unwrap();
            }
            4 => write!(out, "{s}'").unwrap(),
            _ => out.push_str(s),
        }
    }
    /// One input, from the first letter to the commit.
    fn word(&mut self, out: &mut String) {
        let n = [1, 1, 2, 2, 2, 2, 3, 3, 4, 5, 7, 10][self.below(12)];
        for _ in 0..n {
            self.spell(out);
        }
        match self.below(24) {
            0 => out.push_str("{Page_Down}{space}{space}{space}"),
            1 => out.push_str("{Page_Down}{Page_Down}{Page_Up}2{space}{space}"),
            2 => out.push_str("{Down}{Down}{Up}{space}{space}{space}{space}"),
            3 => out.push_str("{Return}"),
            4 => out.push_str("{Escape}"),
            5 => {
                let k = 1 + self.below(6);
                out.push_str(&"{BackSpace}".repeat(k));
                self.spell(out);
                out.push_str("{space}{space}{space}{space}");
            }
            6 => {
                out.push_str("{Left}{Left}");
                self.spell(out);
                out.push_str("{space}{space}{space}{End}{space}{space}");
            }
            7 => out.push_str("{Home}{Right}{space}{space}{space}{space}{space}"),
            8..=11 => write!(out, "{}{{space}}{{space}}{{space}}{{space}}{{space}}{{space}}", 2 + self.below(4)).unwrap(),
            12 => out.push_str("{space}{BackSpace}"), // forgets what it has just learned
            13 => out.push_str(",{space}"),
            14 => out.push_str("{space}."),
            15 => out.push_str("{Shift+Delete}{space}{space}"),
            16 => write!(out, "{}", ["{Control+Delete}{space}", "{Tab}{space}{space}", "{Shift_L}{Release+Shift_L}{Shift_L}{Release+Shift_L}"][self.below(3)]).unwrap(),
            _ => out.push_str("{space}{space}{space}{space}{space}{space}"),
        }
    }
    /// Lines of a keys file. Some things are typed several times, as people do.
    pub fn write(&mut self, inputs: usize) -> String {
        let mut out = String::new();
        let mut before: Vec<String> = Vec::new();
        for _ in 0..inputs {
            let mut line = String::new();
            for _ in 0..1 + self.below(3) {
                if !before.is_empty() && self.below(3) == 0 {
                    let i = self.below(before.len());
                    line.push_str(&before[i]);
                } else {
                    let mut w = String::new();
                    self.word(&mut w);
                    if before.len() < 60 { before.push(w.clone()) } else { let i = self.below(60); before[i] = w.clone() }
                    line.push_str(&w);
                }
            }
            writeln!(out, "random\t{line}").unwrap();
        }
        out
    }
}
