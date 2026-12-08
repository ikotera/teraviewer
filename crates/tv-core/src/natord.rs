//! 自然順の並べ替え（ページの並び）。
//!
//! - 数字の並びは数として比べる（`2.jpg` < `10.jpg`）。全角の数字（`０`〜`９`）も数として扱う。
//! - 名前は NFC に正規化してから比べる（SMB・macOS の NFD の名前と、NFC の名前を同じに並べる）。
//! - 文字は大文字・小文字を区別せずに比べ、同じなら元の文字で比べる（並びを一意に決める）。
//! - パスは `/` で区切った部分ごとに比べる（フォルダの中身がまとまって並ぶ）。

use std::cmp::Ordering;

use unicode_normalization::UnicodeNormalization;

/// 数字1文字の値（ASCII と全角の数字）。
fn digit_value(c: char) -> Option<u32> {
    match c {
        '0'..='9' => Some(c as u32 - '0' as u32),
        '０'..='９' => Some(c as u32 - '０' as u32),
        _ => None,
    }
}

#[derive(Debug)]
enum Chunk {
    /// 数字の並び（先頭の 0 を除いた値の数字列と、先頭の 0 の個数）。
    Num {
        digits: Vec<u8>,
        leading_zeros: usize,
    },
    /// 数字でない並び（比較用に小文字にした文字列）。
    Text(String),
}

fn chunks(s: &str) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if digit_value(c).is_some() {
            let mut digits = Vec::new();
            let mut leading_zeros = 0;
            while let Some(&d) = chars.peek() {
                let Some(v) = digit_value(d) else { break };
                if v == 0 && digits.is_empty() {
                    leading_zeros += 1;
                } else {
                    digits.push(v as u8);
                }
                chars.next();
            }
            out.push(Chunk::Num {
                digits,
                leading_zeros,
            });
        } else {
            let mut text = String::new();
            while let Some(&d) = chars.peek() {
                if digit_value(d).is_some() {
                    break;
                }
                text.extend(d.to_lowercase());
                chars.next();
            }
            out.push(Chunk::Text(text));
        }
    }
    out
}

fn cmp_chunks(a: &[Chunk], b: &[Chunk]) -> Ordering {
    let mut zeros_tiebreak = Ordering::Equal;
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = match (x, y) {
            (
                Chunk::Num {
                    digits: da,
                    leading_zeros: za,
                },
                Chunk::Num {
                    digits: db,
                    leading_zeros: zb,
                },
            ) => {
                let o = da.len().cmp(&db.len()).then_with(|| da.cmp(db));
                if o == Ordering::Equal && zeros_tiebreak == Ordering::Equal {
                    // 値が同じなら 0 の多い方を後にする（`1` < `01`）。最初の差だけを使う
                    zeros_tiebreak = za.cmp(zb);
                }
                o
            }
            // 数字は文字より前（`1.jpg` < `a.jpg`。一般のファイラーと同じ）
            (Chunk::Num { .. }, Chunk::Text(_)) => Ordering::Less,
            (Chunk::Text(_), Chunk::Num { .. }) => Ordering::Greater,
            (Chunk::Text(ta), Chunk::Text(tb)) => ta.cmp(tb),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len()).then(zeros_tiebreak)
}

/// 名前1つの自然順の比較（NFC に正規化してから比べる）。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let na: String = a.nfc().collect();
    let nb: String = b.nfc().collect();
    cmp_chunks(&chunks(&na), &chunks(&nb)).then_with(|| na.cmp(&nb))
}

/// パスの自然順の比較（`/` で区切った部分ごとに [`natural_cmp`]）。
pub fn natural_cmp_path(a: &str, b: &str) -> Ordering {
    let mut pa = a.split('/');
    let mut pb = b.split('/');
    loop {
        match (pa.next(), pb.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                // 一方が最後の部分（ファイル）で他方がまだフォルダの途中なら、ファイルを先にする
                let x_last = pa.clone().next().is_none();
                let y_last = pb.clone().next().is_none();
                if x_last != y_last {
                    return if x_last {
                        Ordering::Less
                    } else {
                        Ordering::Greater
                    };
                }
                let o = natural_cmp(x, y);
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

/// 名前を NFC に正規化する。
pub fn nfc(s: &str) -> String {
    s.nfc().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut v: Vec<&str>) -> Vec<&str> {
        v.sort_by(|a, b| natural_cmp_path(a, b));
        v
    }

    #[test]
    fn numbers_compare_as_numbers() {
        assert_eq!(
            sorted(vec![
                "10.jpg",
                "2.jpg",
                "1.jpg",
                "img100.png",
                "img20.png",
                "img3.png"
            ]),
            vec![
                "1.jpg",
                "2.jpg",
                "10.jpg",
                "img3.png",
                "img20.png",
                "img100.png"
            ]
        );
    }

    #[test]
    fn leading_zeros_and_huge_numbers() {
        assert_eq!(
            sorted(vec!["01.jpg", "1.jpg", "001.jpg"]),
            vec!["1.jpg", "01.jpg", "001.jpg"]
        );
        // u64 を超える桁でも panic しない
        assert_eq!(
            natural_cmp(
                "p99999999999999999999999999.jpg",
                "p100000000000000000000000000.jpg"
            ),
            Ordering::Less
        );
    }

    #[test]
    fn case_insensitive_then_stable() {
        assert_eq!(natural_cmp("A.jpg", "a.jpg"), "A.jpg".cmp("a.jpg"));
        assert_eq!(natural_cmp("b.jpg", "A.jpg"), Ordering::Greater);
    }

    #[test]
    fn fullwidth_digits() {
        assert_eq!(
            sorted(vec!["第１０話", "第２話", "第1話"]),
            vec!["第1話", "第２話", "第１０話"]
        );
    }

    #[test]
    fn nfd_equals_nfc() {
        let nfc_name = "\u{30AC}1.jpg"; // ガ（合成済み）
        let nfd_name = "\u{30AB}\u{3099}1.jpg"; // カ＋濁点
        assert_ne!(nfc_name, nfd_name);
        assert_eq!(natural_cmp(nfc_name, nfd_name), Ordering::Equal);
        assert_eq!(
            sorted(vec!["ガ2.jpg", "ガ10.jpg", "ガ1.jpg"]),
            vec!["ガ1.jpg", "ガ2.jpg", "ガ10.jpg"]
        );
    }

    #[test]
    fn paths_by_component() {
        assert_eq!(
            sorted(vec![
                "vol10/1.jpg",
                "vol2/10.jpg",
                "vol2/9.jpg",
                "cover.jpg"
            ]),
            vec!["cover.jpg", "vol2/9.jpg", "vol2/10.jpg", "vol10/1.jpg"]
        );
    }
}
