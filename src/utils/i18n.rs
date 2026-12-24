// src/utils/i18n.rs
// Lightweight locale & string formatting helpers.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    EnUs,
    EnIn,
    Ar,
}

pub fn translate(locale: Locale, key: &str) -> &'static str {
    match (locale, key) {
        (Locale::EnUs, "empty_folder") => "This folder is empty",
        (Locale::EnIn, "empty_folder") => "This folder is empty",
        (Locale::Ar, "empty_folder") => "هذا المجلد فارغ",
        (Locale::EnUs, "delete_confirm") => "Delete Permanently?",
        (Locale::EnIn, "delete_confirm") => "Delete Permanently?",
        (Locale::Ar, "delete_confirm") => "حذف نهائي؟",
        _ => "Missing translation",
    }
}

pub fn format_count(locale: Locale, n: u64) -> String {
    let s = n.to_string();
    match locale {
        Locale::EnIn => {
            if s.len() <= 3 {
                return s;
            }
            let (head, tail) = s.split_at(s.len() - 3);
            let mut out = String::new();
            for (i, ch) in head.chars().rev().enumerate() {
                if i > 0 && i % 2 == 0 {
                    out.push(',');
                }
                out.push(ch);
            }
            let head_fmt: String = out.chars().rev().collect();
            format!("{},{}", head_fmt, tail)
        }
        _ => {
            let mut out = String::new();
            for (i, ch) in s.chars().rev().enumerate() {
                if i > 0 && i % 3 == 0 {
                    out.push(',');
                }
                out.push(ch);
            }
            out.chars().rev().collect()
        }
    }
}
