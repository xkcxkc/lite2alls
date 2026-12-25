//! 使用系统代码页 936 的 GB2312 一级字区表，与原版索引首字母一致。
use windows::{core::PCSTR, Win32::Globalization::WideCharToMultiByte};

const FIRST: [i32; 23] = [
    1601, 1637, 1833, 2078, 2274, 2302, 2433, 2594, 2787, 3106, 3212, 3472, 3635, 3722, 3730, 3858,
    4027, 4086, 4390, 4558, 4684, 4925, 5249,
];

pub(super) fn initial(ch: char) -> Option<char> {
    if ch.is_ascii() {
        return ch.is_ascii_alphanumeric().then(|| ch.to_ascii_lowercase());
    }
    if ch.len_utf16() != 1 {
        return None;
    }
    let mut pair = [0u8; 2];
    // 单个 UTF-16 码元，双字节输出缓冲区的实际大小由绑定传递。
    let n =
        unsafe { WideCharToMultiByte(936, 0, &[ch as u16], Some(&mut pair), PCSTR::null(), None) };
    if n != 2 || !(161..=254).contains(&pair[1]) {
        return None;
    }
    let code = (pair[0] as i32 - 160) * 100 + pair[1] as i32 - 160;
    if !(1601..=5589).contains(&code) {
        return None;
    }
    Some(b"abcdefghjklmnopqrstwxyz"[FIRST.partition_point(|&start| start <= code) - 1] as char)
}

pub fn initials(name: &str) -> String {
    name.chars().filter_map(initial).collect()
}

fn rank(query: &str, value: &str) -> i32 {
    if value.is_empty() {
        return 0;
    }
    let lower = value.to_lowercase();
    if let Some(pos) = lower.find(query) {
        return if query == lower {
            1200
        } else if pos == 0 {
            1100
        } else {
            1000
        };
    }
    if !query.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return 0;
    }
    let py = initials(value);
    if py.contains(query) {
        return 800;
    }
    if lower.starts_with("uu") && format!("yy{}", &py[2..]).contains(query) {
        return 750;
    }
    let mut chars = py.bytes();
    if query.bytes().all(|q| chars.any(|c| c == q)) {
        500
    } else {
        0
    }
}

pub fn score(query: &str, name: &str, target_path: &str, category_name: &str) -> i32 {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return 0;
    }
    rank(&query, name)
        .max(rank(&query, target_path) - 80)
        .max(rank(&query, category_name) - 120)
}

pub struct PinyinSearch;
impl PinyinSearch {
    pub fn initials(name: &str) -> String {
        initials(name)
    }
    pub fn score(query: &str, name: &str, target_path: &str, category_name: &str) -> i32 {
        score(query, name, target_path, category_name)
    }
}
