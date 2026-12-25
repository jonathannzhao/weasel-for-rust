// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Turning bytes into characters, and characters into paragraphs.
//!
//! Everything here works on what a stranger sent us: no input may panic, no
//! decoder may be trusted to agree with its name.
use crate::{Error, MAX_CHARS};
use std::borrow::Cow;

/// What a file looks like from its first bytes, whatever its name says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Compound,
    Rtf,
    Html,
    Xml,
    Palm,
    Pdf,
    Text,
    Binary,
}

pub fn kind(bytes: &[u8]) -> Kind {
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") || bytes.starts_with(b"PK\x07\x08") {
        return Kind::Zip;
    }
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return Kind::Compound;
    }
    if bytes.starts_with(b"{\\rtf") {
        return Kind::Rtf;
    }
    if bytes.starts_with(b"%PDF-") {
        return Kind::Pdf;
    }
    if bytes.len() >= 68
        && (&bytes[60..68] == b"BOOKMOBI" || &bytes[60..68] == b"TEXtREAd")
    {
        return Kind::Palm;
    }
    let head = &bytes[..bytes.len().min(4096)];
    let mut start = 0;
    while start < head.len() && head[start].is_ascii_whitespace() {
        start += 1;
    }
    let rest = &head[start..];
    if rest.starts_with(b"<") {
        let low: Vec<u8> = rest.iter().take(512).map(|b| b.to_ascii_lowercase()).collect();
        let s = &low[..];
        if s.starts_with(b"<!doctype html")
            || s.starts_with(b"<html")
            || s.windows(4).any(|w| w == b"<htm")
            || s.windows(5).any(|w| w == b"<body")
            || s.windows(5).any(|w| w == b"<head")
        {
            return Kind::Html;
        }
        if s.starts_with(b"<?xml") || s.starts_with(b"<!doctype") {
            return Kind::Xml;
        }
    }
    if looks_like_text(bytes) { Kind::Text } else { Kind::Binary }
}

/// No zero bytes and a plausible decoding: what a person could have written.
pub fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) || bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    let head = &bytes[..bytes.len().min(1 << 16)];
    if head.contains(&0) {
        // UTF-16 has zeros in it. A container such as CHM has long runs of
        // zeros too, so a zero pattern alone is not enough: the code units
        // must also look like writing.
        return utf16_ok(head, encoding_rs::UTF_16LE) || utf16_ok(head, encoding_rs::UTF_16BE);
    }
    true
}

fn utf16_ok(bytes: &[u8], enc: &'static encoding_rs::Encoding) -> bool {
    let even = bytes.len() & !1;
    if even < 4 {
        return false;
    }
    let (cow, _, err) = enc.decode(&bytes[..even]);
    if err {
        return false;
    }
    let mut total = 0usize;
    let mut bad = 0usize;
    let mut zeros = 0usize;
    let mut common = 0usize;
    for &b in &bytes[..even] {
        if b == 0 {
            zeros += 1;
        }
    }
    for c in cow.chars() {
        total += 1;
        if c == '\0' || (c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
            bad += 1;
        }
        if is_common(c) {
            common += 1;
        }
    }
    // Plain ASCII read as UTF-16 becomes a run of CJK code units with no
    // spaces or punctuation, and only the odd accidental common character;
    // real UTF-16 either has the zero high bytes of Latin text or a healthy
    // share of frequent Chinese characters.
    let zero_parity = zeros * 20 >= even;
    total >= 2 && bad * 20 <= total && (zero_parity || common * 8 >= total)
}

fn utf16_hint(bytes: &[u8]) -> (bool, bool) {
    if bytes.len() < 2 {
        return (false, false);
    }
    let pairs = bytes.len().min(4096) / 2;
    let mut even_zero = 0usize;
    let mut odd_zero = 0usize;
    let mut even_common = 0usize;
    let mut odd_common = 0usize;
    for i in 0..pairs {
        let a = bytes[2 * i];
        let b = bytes[2 * i + 1];
        if a == 0 {
            even_zero += 1;
        }
        if b == 0 {
            odd_zero += 1;
        }
        if (0x4E..=0x9F).contains(&a) {
            even_common += 1;
        }
        if (0x4E..=0x9F).contains(&b) {
            odd_common += 1;
        }
    }
    let n = pairs.max(1);
    let le = odd_zero * 10 >= n * 3 || odd_common * 2 >= n;
    let be = even_zero * 10 >= n * 3 || even_common * 2 >= n;
    (le, be)
}

/// The characters of a document. UTF-8 is borrowed when it already is UTF-8.
pub fn decode(bytes: &[u8]) -> Cow<'_, str> {
    if bytes.is_empty() {
        return Cow::Borrowed("");
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return decode_with(encoding_rs::UTF_16LE, &bytes[2..]);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return decode_with(encoding_rs::UTF_16BE, &bytes[2..]);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(s);
    }
    // A byte-order mark is not the only way UTF-16 arrives, and Chinese text
    // in UTF-16 has no zero bytes at all, so look at the code units too.
    let head = &bytes[..bytes.len().min(1 << 16)];
    let (le, be) = utf16_hint(head);
    if le && utf16_ok(head, encoding_rs::UTF_16LE) {
        return decode_with(encoding_rs::UTF_16LE, bytes);
    }
    if be && utf16_ok(head, encoding_rs::UTF_16BE) {
        return decode_with(encoding_rs::UTF_16BE, bytes);
    }
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(bytes, true);
    let guessed = detector.guess(None, chardetng::Utf8Detection::Allow);
    // Short GBK and Big5 texts are hard to tell apart (and chardetng often
    // says Shift-JIS for Big5), so every candidate is scored on how much the
    // result looks like real writing. The detector's own answer gets a small
    // bonus, which settles ties.
    let mut best: Option<(i64, Cow<'_, str>)> = None;
    for enc in [guessed, encoding_rs::GBK, encoding_rs::BIG5, encoding_rs::SHIFT_JIS, encoding_rs::WINDOWS_1252] {
        let (cow, _, err) = enc.decode(bytes);
        let mut s = text_score(&cow);
        if err {
            s -= 500;
        }
        if enc == guessed {
            s += 2;
        }
        if best.as_ref().is_none_or(|(b, _)| s > *b) {
            best = Some((s, cow));
        }
    }
    best.map_or_else(|| guessed.decode(bytes).0, |(_, cow)| cow)
}

fn is_common(c: char) -> bool {
    static SET: std::sync::OnceLock<std::collections::HashSet<char>> = std::sync::OnceLock::new();
    SET.get_or_init(|| COMMON.chars().collect()).contains(&c)
}

fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F)
}

fn text_score(s: &str) -> i64 {
    let mut score = 0i64;
    let mut cjk = 0i64;
    let mut ascii = 0i64;
    for c in s.chars() {
        if c == '\u{FFFD}' {
            score -= 200;
        } else if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
            score -= 100;
        } else if is_kana(c) {
            // Kana are real writing, but a Chinese input method should prefer
            // the reading that yields Chinese when a legacy code page is
            // ambiguous (Big5 bytes read as GBK often become kana).
            score += 1;
        } else if is_cjk(c) {
            score += 3;
            cjk += 1;
        } else if is_cjk_punct(c) || ('\u{AC00}'..='\u{D7AF}').contains(&c) {
            score += 1;
        } else if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() {
            score += 1;
            ascii += 1;
        } else if ('\u{C0}'..='\u{24F}').contains(&c) {
            score -= 1;
        } else if ('\u{FF61}'..='\u{FF9F}').contains(&c) {
            score -= 3;
        }
        if is_common(c) {
            score += 5;
        }
    }
    // One accidental CJK character in a long run of ASCII is what a
    // two-byte code page does to a western text with an accent, not a
    // Chinese sentence.
    if cjk > 0 && cjk <= 2 && ascii >= 10 * cjk {
        score -= 12;
    }
    score
}

fn decode_with<'a>(enc: &'static encoding_rs::Encoding, bytes: &'a [u8]) -> Cow<'a, str> {
    let (cow, _, err) = enc.decode(bytes);
    if err { Cow::Owned(cow.replace('\u{FFFD}', "")) } else { cow }
}

/// Text declared in an XML or HTML header, or the usual detection.
pub fn decode_xml(bytes: &[u8]) -> Cow<'_, str> {
    if let Some(enc) = declared_encoding(bytes) {
        if let Ok(s) = std::str::from_utf8(bytes) {
            // A declaration of UTF-8 that is true: no copying.
            if enc == encoding_rs::UTF_8 {
                return Cow::Borrowed(s);
            }
        }
        if enc == encoding_rs::UTF_16LE || enc == encoding_rs::UTF_16BE {
            return decode(bytes);
        }
        let (cow, _, err) = enc.decode(bytes);
        if !err {
            return cow;
        }
    }
    decode(bytes)
}

pub fn decode_html(bytes: &[u8]) -> Cow<'_, str> {
    decode_xml(bytes)
}

fn declared_encoding(bytes: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("charset") {
        let after = from + at + "charset".len();
        let rest = &lower[after..];
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
        let rest = rest.trim_start_matches(|c: char| c == '"' || c == '\'');
        let label: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        if !label.is_empty() {
            if let Some(enc) = encoding_rs::Encoding::for_label(label.as_bytes()) {
                return Some(enc);
            }
        }
        from = after;
        if from >= lower.len() {
            break;
        }
    }
    None
}

/// Characters that appear so often in Chinese prose that their presence is a
/// good sign that a legacy code page was read the right way round. Simplified
/// and traditional forms are both here; Japanese and Korean are not.
const COMMON: &str = "的一是不了人我在有他这为之大来以个中上们到说国和地也子时道出而要于就下得可你年生自会那后能对着事其里所去行过家十用发天如然作方成者多日都三小军二无同么经法当起与好看学进种将还分此心前面又定见只主没公从\
一乙二十丁厂七卜人入八九几儿了力乃刀又三于干亏士工土才寸下大丈与万上小口山巾千乞川亿个勺久凡及夕丸么广亡门义之尸弓己已子卫也女飞刃习叉马乡丰王井开夫天无元专云扎艺木五支厅不太犬区历尤友匹车巨牙屯比互切瓦止少日中冈贝内水见午牛手毛气升长仁什片仆化仇币仍仅斤爪反介父从今凶分乏公仓月氏勿欠风丹匀乌凤勾文六方火为斗忆订计户认心尺引丑巴孔队办以允予劝双书幻玉刊示末未击打巧正扑扒功扔去甘世古节本术可丙左厉右石布龙平灭轧东卡北占业旧帅归且旦目叶甲申叮电号田由史只央兄叼叫另叨叹四生失禾丘付仗代仙们仪白仔他斥瓜乎丛令用甩印乐句匆册犯外处冬鸟务包饥主市立闪兰半汁汇头汉宁穴它讨写让礼训必议讯记永司尼民出辽奶奴加召皮边发孕圣对台矛纠母幼丝\
式刑动扛寺吉扣考托老执巩圾扩扫地扬场耳共芒亚芝朽朴机权过臣再协西压厌在有百存而页匠夸夺灰达列死成夹轨邪划迈毕至此贞师尘尖劣光当早吐吓虫曲团同吊吃因吸吗屿帆岁回岂刚则肉网年朱先丢舌竹迁乔伟传乒乓休伍伏优伐延件任伤价份华仰仿伙伪自血向似后行舟全会杀合兆企众爷伞创肌朵杂危旬旨负各名多争色壮冲冰庄庆亦刘齐交次衣产决充妄闭问闯羊并关米灯州汗污江池汤忙兴宇守宅字安讲军许论农讽设访寻那迅尽导异孙阵阳收阶阴防奸如妇好她妈戏羽观欢买红纤级约纪驰巡寿弄麦形进戒吞远违运扶抚坛技坏扰拒找批扯址走抄坝贡攻赤折抓扮抢孝均抛投坟抗坑坊抖护壳志块扭声把报却劫芽花芹芬苍芳严芦劳克苏杆杠杜材村杏极李杨求更束豆两丽医辰励否还歼来连步坚旱盯呈时吴助县里呆园旷围呀吨足邮男困吵串员听吩吹呜吧吼别岗帐财针钉告我乱利秃秀私每兵估体何但伸作伯伶佣低你住位伴身皂佛近彻役返余希坐谷妥含邻岔肝肚肠龟免狂犹角删条卵岛迎饭饮系言冻状亩况床库疗应冷这序辛弃冶忘闲间闷判灶灿弟汪沙汽沃泛沟没沈沉怀忧快完宋宏牢究穷灾良证启评补初社识诉诊词译君灵即层尿尾迟局改张忌际陆阿陈阻附妙妖妨努忍劲鸡驱纯纱纳纲驳纵纷纸纹纺驴纽奉玩环武青责现表规抹拢拔拣担坦押抽拐拖拍者顶拆拥抵拘势抱垃拉拦拌幸招坡披拨择抬其取苦若茂苹苗英范直茄茎茅林枝杯柜析板松枪构杰述枕丧或画卧事刺枣雨卖矿码厕奔奇奋态欧垄妻轰顷转斩轮软到非叔肯齿些虎虏肾贤尚旺具果味昆国昌畅明易昂典固忠咐呼鸣咏呢岸岩帖罗帜岭凯败贩购图钓制知垂牧物乖刮秆和季委佳侍供使例版侄侦侧凭侨佩货依的迫质欣征往爬彼径所舍金命斧爸采受乳贪念贫肤肺肢肿胀朋股肥服胁周昏鱼兔狐忽狗备饰饱饲变京享店夜庙府底剂郊废净盲放刻育闸闹郑券卷单炒炊炕炎炉沫浅法泄河沾泪油泊沿泡注泻泳泥沸波泼泽治怖性怕怜怪学宝宗定宜审宙官空帘实试郎诗肩房诚衬衫视话诞询该详建肃录隶居届刷屈弦承孟孤陕降限妹姑姐姓始驾参艰线练组细驶织终驻驼绍经贯奏春帮珍玻毒型挂封持项垮挎城挠政赴赵挡挺括拴拾挑指垫挣挤拼挖按挥挪某甚革荐巷带草茧茶荒茫荡荣故胡南药标枯柄栋相查柏柳柱柿栏树要咸威歪研砖厘厚砌砍面耐耍牵残殃轻鸦皆背战点临览竖省削尝是盼眨哄显哑冒映星昨畏趴胃贵界虹虾蚁思蚂虽品咽骂勋哗咱响哈咬咳哪炭峡罚贱贴骨钞钟钢钥钩卸缸拜看矩怎牲选适秒香种秋科重复竿段便俩贷顺修保促侮俭俗俘信皇泉鬼侵追俊盾待律很须叙剑逃食盆胆胜胞胖脉勉狭狮独狡狱狠贸怨急饶蚀饺饼弯将奖哀亭亮度迹庭疮疯疫疤姿亲音帝施闻阀阁差养美姜叛送类迷前首逆总炼炸炮烂剃洁洪洒浇浊洞测洗活派洽染济洋洲浑浓津恒恢恰恼恨举觉宣室宫宪突穿窃客冠语扁袄祖神祝误诱说诵垦退既屋昼费陡眉孩除险院娃姥姨姻娇怒架贺盈勇怠柔垒绑绒结绕骄绘给络骆绝绞统耕耗艳泰珠班素蚕顽盏匪捞栽捕振载赶起盐捎捏埋捉捆捐损都哲逝捡换挽热恐壶挨耻耽恭莲莫荷获晋恶真框桂档桐株桥桃格校核样根索哥速逗栗配翅辱唇夏砸砰础破原套逐烈殊顾轿较顿毙致柴桌虑监紧党晒眠晓鸭晃晌晕蚊哨哭恩唤啊唉罢峰圆贼贿钱钳钻铁铃铅缺氧特牺造乘敌秤租积秧秩称秘透笔笑笋债借值倚倾倒倘俱倡候俯倍倦健臭射躬息徒徐舰舱般航途拿爹爱颂翁脆脂胸胳脏胶脑狸狼逢留皱饿恋桨浆衰高席准座脊症病疾疼疲效离唐资凉站剖竞部旁旅畜阅羞瓶拳粉料益兼烤烘烦烧烛烟烙递涛浙涝酒涉消浩海涂浴浮流润浪浸涨烫涌悟悄悔悦害宽家宵宴宾窍窄容宰案请朗诸读扇袜袖袍被祥课谁调冤谅谈谊剥恳展剧屑弱陵陶陷陪娱娘通能难预桑绢绣验继球理捧堵描域掩捷排掉推堆掀授教掏掠培接控探据掘职基著勒黄萌萝菌菜萄菊萍菠营械梦梢梅检梳梯桶救副票戚爽聋袭盛雪辅辆虚雀堂常匙晨睁眯眼悬野啦晚啄距跃略蛇累唱患唯崖崭崇圈铜铲银甜梨犁移笨笼笛符第敏做袋悠偿偶偷您售停偏假得衔盘船斜盒鸽悉欲彩领脚脖脸脱象够猜猪猎猫猛馅馆凑减毫麻痒痕廊康庸鹿盗章竟商族旋望率着盖粘粗粒断剪兽清添淋淹渠渐混渔淘液淡深婆梁渗情惜惭悼惧惕惊惨惯寇寄宿窑密谋谎祸谜逮敢屠弹随蛋隆隐婚婶颈绩绪续骑绳维绵绸绿琴斑替款堪搭塔越趁趋超提博揭喜插揪搜煮援裁搁搂搅握揉斯期欺联散惹葬葛董葡敬葱落朝辜葵棒棋植森椅椒棵棍棉棚棕惠惑逼厨厦硬确雁殖裂雄暂雅辈悲紫辉敞赏掌晴暑最量喷晶喇遇喊景践跌跑遗蛙蛛蜓喝喂喘喉幅帽赌赔黑铸铺链销锁锄锅锈锋锐短智毯鹅剩稍程稀税筐等筑策筛筒答筋筝傲傅牌堡集焦傍储奥街惩御循艇舒番释禽腊脾腔鲁猾猴然馋装蛮就痛童阔善羡普粪尊道曾焰港湖渣湿温渴滑湾渡游滋溉愤慌惰愧愉慨割寒富窜窝窗遍裕裤裙谢谣谦属屡强粥疏隔隙絮嫂登缎缓编骗缘瑞魂肆摄摸填搏塌鼓摆携搬摇搞塘摊蒜勤鹊蓝墓幕蓬蓄蒙蒸献禁楚想槐榆楼概赖酬感碍碑碎碰碗碌雷零雾雹输督龄鉴睛睡睬鄙愚暖盟歇暗照跨跳跪路跟遣蛾蜂嗓置罪罩错锡锣锤锦键锯矮辞稠愁筹签简毁舅鼠催傻像躲微愈遥腰腥腹腾腿触解酱痰廉新韵意粮数煎塑慈煤煌满漠源滤滥滔溪溜滚滨粱滩慎誉塞谨福群殿辟障嫌嫁叠缝缠静碧璃墙撇嘉摧截誓境摘摔聚蔑慕暮蔑蔬蔽模榴榜榨歌遭酷酿酸磁愿需弊裳颗嗽蜻蜡蝇蜘赚锹锻舞稳算箩管僚鼻魄貌膜膊膀鲜疑馒裹敲豪膏遮腐瘦辣竭端旗精歉熄熔漆漂漫滴演漏慢寨赛察蜜谱嫩翠熊凳骡缩慧撕撒趣趟撑播撞撤增聪鞋蕉蔬横槽樱橡飘醋醉震霉瞒题暴瞎影踢踏踩踪蝶蝴蝠蝎蝌蝗蝉嘿嘱镇靠稻黎稿稼箱篓箭篇僵躺僻德艘膝膛熟摩颜毅糊遵潜潮懂额慰劈操燕薯薪薄颠橘整融醒餐嘴蹄器赠默镜赞篮邀衡膨雕磨凝辨辩糖糕燃澡激懒壁避缴戴擦鞠藏霜霞瞧蹈螺穗繁辫赢糟糠燥臂翼骤鞭覆蹦镰翻鹰警攀蹲颤瓣爆疆壤耀躁嚼嚷籍魔灌蠢霸露囊";


/// A paragraph under construction. One finished paragraph is one line.
///
/// The current line is kept apart so that trailing spaces and blank lines can
/// be dropped without walking the finished text again.
pub struct Out {
    pub text: String,
    pub pages: u32,
    pub pictures: u32,
    pub cut: bool,
    cur: String,
    chars: usize,
    cur_chars: usize,
}

impl Out {
    pub fn new() -> Self {
        Out { text: String::new(), pages: 0, pictures: 0, cut: false, cur: String::new(), chars: 0, cur_chars: 0 }
    }

    pub fn with_capacity(n: usize) -> Self {
        let mut o = Out::new();
        o.text.reserve(n.min(MAX_CHARS * 3));
        o
    }

    pub fn space(&mut self) {
        if !self.cur.is_empty() && !self.cur.ends_with(' ') {
            self.cur.push(' ');
            self.cur_chars += 1;
        }
    }

    /// Adds text, collapsing runs of white space and treating newlines as
    /// paragraph ends. Control characters are not words and go away.
    pub fn push(&mut self, s: &str) {
        if self.cut || s.is_empty() {
            return;
        }
        if self.chars + self.cur_chars >= MAX_CHARS {
            self.end_line();
            self.cut = true;
            return;
        }
        // Most of a Chinese document is one run without spaces or controls;
        // appending it whole is much faster than a match per character.
        let mut n = 0usize;
        let mut simple = true;
        for c in s.chars() {
            if c.is_whitespace() || c.is_control() || c == '\u{FEFF}' {
                simple = false;
                break;
            }
            n += 1;
        }
        if simple {
            if self.chars + self.cur_chars + n <= MAX_CHARS {
                self.cur.push_str(s);
                self.cur_chars += n;
                return;
            }
        }
        for ch in s.chars() {
            self.push_char(ch);
        }
    }

    pub fn push_char(&mut self, ch: char) {
        if self.cut {
            return;
        }
        if self.chars + self.cur_chars >= MAX_CHARS {
            self.end_line();
            self.cut = true;
            return;
        }
        match ch {
            '\r' => {}
            '\n' | '\u{2028}' | '\u{2029}' => self.end_line(),
            '\t' | '\u{0B}' | '\u{0C}' => self.space(),
            c if c.is_whitespace() => self.space(),
            c if c.is_control() || c == '\u{FEFF}' => {}
            c => {
                self.cur.push(c);
                self.cur_chars += 1;
            }
        }
    }

    pub fn push_spaces(&mut self, n: usize) {
        if self.cut || n == 0 || self.cur.is_empty() {
            return;
        }
        if self.chars + self.cur_chars >= MAX_CHARS {
            self.end_line();
            self.cut = true;
            return;
        }
        for _ in 0..n.min(256) {
            if !self.cur.ends_with(' ') {
                self.cur.push(' ');
                self.cur_chars += 1;
            }
        }
    }

    pub fn end_line(&mut self) {
        if self.cut {
            self.cur.clear();
            self.cur_chars = 0;
            return;
        }
        let len = self.cur.trim_end().len();
        if len == 0 {
            self.cur.clear();
            self.cur_chars = 0;
            return;
        }
        let add = self.cur_chars + 1;
        if self.chars + add > MAX_CHARS {
            let room = MAX_CHARS.saturating_sub(self.chars);
            let at = self.cur[..len].char_indices().nth(room).map_or(len, |(i, _)| i);
            self.text.push_str(&self.cur[..at]);
            self.chars += self.cur[..at].chars().count();
            self.cut = true;
            self.cur.clear();
            self.cur_chars = 0;
            return;
        }
        self.text.push_str(&self.cur[..len]);
        self.text.push('\n');
        self.chars += add;
        self.cur.clear();
        self.cur_chars = 0;
    }

    /// Ends a paragraph and leaves one blank line, for formats where a blank
    /// line carries meaning (slides, chapters).
    pub fn end_para(&mut self) {
        self.end_line();
        if !self.text.ends_with("\n\n") && !self.text.is_empty() {
            self.text.push('\n');
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.cur.is_empty()
    }

    pub fn finish(mut self) -> crate::Text {
        self.end_line();
        if self.text.ends_with('\n') {
            self.text.pop();
        }
        crate::Text { text: self.text, pages: self.pages, pictures: self.pictures, cut: self.cut }
    }

    /// The same, after joining lines that a page wrapped at 60-80 columns.
    /// The joining walks the whole text, so it asks whether to stop as it goes.
    pub fn finish_wrapped_with(self, progress: &crate::Progress) -> Result<crate::Text, Error> {
        let text = self.finish();
        let joined = join_wrapped_with(&text.text, progress)?;
        Ok(crate::Text { text: joined, ..text })
    }
}

impl Default for Out {
    fn default() -> Self {
        Self::new()
    }
}

pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF |
        0x3040..=0x30FF | 0xAC00..=0xD7AF | 0x20000..=0x2FA1F)
}

fn is_cjk_punct(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x303F | 0xFF00..=0xFF65 | 0xFE30..=0xFE4F)
}

pub fn display_width(s: &str) -> usize {
    s.chars().map(|c| if is_cjk(c) || is_cjk_punct(c) { 2 } else { 1 }).sum()
}

/// Joins the lines of a paragraph that was wrapped at 60-80 columns.
///
/// The condition is deliberately narrow: both sides Chinese, both lines long
/// as their neighbours, so that a list of short Chinese paragraphs is not
/// welded into one. The final, shorter line of a wrapped paragraph is joined
/// when the two lines before it show that a wrap is going on.
pub fn join_wrapped_with(s: &str, progress: &crate::Progress) -> Result<String, Error> {
    join_wrapped_inner(s, Some(progress))
}

fn join_wrapped_inner(s: &str, progress: Option<&crate::Progress>) -> Result<String, Error> {
    // Wrapped paragraphs have tens of characters per line; a file with more
    // than a million lines is a log, not prose, and a Vec of every line would
    // cost more memory than the text itself.
    if memchr::memchr_iter(b'\n', s.as_bytes()).take(1_000_001).count() > 1_000_000 {
        return Ok(s.to_string());
    }
    let lines: Vec<&str> = s.split('\n').collect();
    if lines.len() < 2 {
        return Ok(s.to_string());
    }
    let mut widths: Vec<usize> = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        if i % 4096 == 0 {
            if let Some(p) = progress {
                p.set(i, lines.len());
                p.go_on()?;
            }
        }
        widths.push(display_width(line.trim()));
    }
    let mut out = String::with_capacity(s.len() + 8);
    let mut i = 0usize;
    while i < lines.len() {
        if i % 4096 == 0 {
            if let Some(p) = progress {
                p.set(i, lines.len());
                p.go_on()?;
            }
        }
        let line = lines[i].trim_end();
        if line.is_empty() {
            out.push('\n');
            i += 1;
            continue;
        }
        let mut joined = false;
        if i + 1 < lines.len() {
            let next = lines[i + 1].trim();
            if !next.is_empty() && should_join(line, next, &widths, i) {
                out.push_str(line);
                joined = true;
            }
        }
        if !joined {
            out.push_str(line);
            out.push('\n');
        }
        i += 1;
    }
    Ok(out)
}

fn should_join(prev: &str, next: &str, widths: &[usize], i: usize) -> bool {
    let (Some(a), Some(b)) = (prev.chars().last(), next.chars().next()) else { return false };
    if !(is_cjk(a) || is_cjk_punct(a)) || !(is_cjk(b) || is_cjk_punct(b)) {
        return false;
    }
    // A heading, a bullet or a table row is not the continuation of a sentence.
    let t = next.trim_start();
    if t.starts_with(['#', '-', '*', '|', '>', '=']) || prev.trim_end().ends_with(['|', ':', ';']) {
        return false;
    }
    let w = widths[i];
    let wn = widths[i + 1];
    let long = |x: usize| (55..=96).contains(&x);
    if !long(w) {
        return false;
    }
    if long(wn) {
        return true;
    }
    // The last line of a wrapped paragraph may be short; accept it when the
    // line before this pair was also long, so a short paragraph is not joined.
    if wn < 8 || i == 0 {
        return false;
    }
    let before = widths[..i].iter().rev().find(|x| **x > 0).copied().unwrap_or(0);
    let after_blank = lines_blank(widths, i + 2);
    long(before) && after_blank
}

fn lines_blank(widths: &[usize], from: usize) -> bool {
    widths.get(from).is_none_or(|w| *w == 0)
}

/// The five XML entities plus the numeric forms; HTML files use many more and
/// the common ones are worth keeping because they are words.
pub fn decode_entities(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[..rest.len().min(32)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        if let Some(c) = entity_char(name) {
            out.push(c);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn entity_char(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let v = if let Some(hex) = num.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        return char::from_u32(v);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{A0}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "zwnj" => '\u{200C}',
        "zwj" => '\u{200D}',
        "shy" => '\u{AD}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "bull" => '•',
        "middot" => '·',
        "dagger" => '†',
        "Dagger" => '‡',
        "permil" => '‰',
        "prime" => '′',
        "Prime" => '″',
        "times" => '×',
        "divide" => '÷',
        "plusmn" => '±',
        "minus" => '−',
        "le" => '≤',
        "ge" => '≥',
        "ne" => '≠',
        "asymp" => '≈',
        "equiv" => '≡',
        "infin" => '∞',
        "sum" => '∑',
        "prod" => '∏',
        "radic" => '√',
        "int" => '∫',
        "part" => '∂',
        "deg" => '°',
        "micro" => 'µ',
        "para" => '¶',
        "sect" => '§',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "curren" => '¤',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "sup1" => '¹',
        "sup2" => '²',
        "sup3" => '³',
        "ordf" => 'ª',
        "ordm" => 'º',
        "not" => '¬',
        "macr" => '¯',
        "acute" => '´',
        "cedil" => '¸',
        "uml" => '¨',
        "iexcl" => '¡',
        "iquest" => '¿',
        "alpha" => 'α',
        "beta" => 'β',
        "gamma" => 'γ',
        "delta" => 'δ',
        "epsilon" => 'ε',
        "lambda" => 'λ',
        "mu" => 'μ',
        "pi" => 'π',
        "sigma" => 'σ',
        "omega" => 'ω',
        "Alpha" => 'Α',
        "Beta" => 'Β',
        "Gamma" => 'Γ',
        "Delta" => 'Δ',
        "Omega" => 'Ω',
        _ => return None,
    })
}

/// Bytes that look like a word: a letter, a CJK character, or at least one of
/// either next to digits. Table cells of pure numbers are not words.
pub fn has_word(s: &str) -> bool {
    s.chars().any(|c| c.is_alphabetic() || is_cjk(c))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big5_beats_the_wrong_shift_jis_guess() {
        let big5 = [0xA4, 0xA4, 0xA4, 0xE5, 0xB4, 0xFA, 0xB8, 0xD5];
        assert_eq!(decode(&big5), "中文測試");
    }

    #[test]
    fn gbk_short_text_is_read() {
        let gbk = [0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4];
        assert_eq!(decode(&gbk), "中文测试");
    }

    #[test]
    fn western_text_with_an_accent_is_not_two_byte() {
        assert_eq!(decode(b"Grundstruktur Pr\xe4sentation:"), "Grundstruktur Präsentation:");
    }

    #[test]
    fn utf16_without_bom_is_text() {
        let mut bytes = Vec::new();
        for u in "中文 UTF-16 文本".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode(&bytes), "中文 UTF-16 文本");
    }
}
