//! Hạn mức gói của CLI (bản GPUI `agent.rs:650`): lấy khi mở panel / hết lượt / bấm làm mới (không chạy định
//! kỳ), ở luồng nền vì phải chạy CLI hoặc gọi mạng. Hiện thành viên "5h 88%" trên thanh phiên.

use branchpad_agent::QuotaItem;

use crate::t;

/// Hạn mức của một CLI.
#[derive(Default)]
pub struct Quota {
    pub loading: bool,
    pub items: Vec<QuotaItem>,
    pub error: Option<String>,
    /// Lần lấy gần nhất (giây Unix); 0 = chưa lấy.
    pub at: i64,
}

/// Không lấy lại nếu lần trước còn mới hơn từng này giây (trừ khi bấm làm mới / hết lượt).
pub const FRESH_SECS: i64 = 300;

impl Quota {
    /// Cần lấy (lại): chưa có, đã cũ, hoặc `force`; đang lấy thì thôi.
    pub fn wants(&self, force: bool, now: i64) -> bool {
        !self.loading && (force || self.at == 0 || now - self.at >= FRESH_SECS)
    }

    /// Tối đa 2 hạn mức sắp hết nhất (hiện trên thanh): (tên ngắn, % còn lại).
    pub fn pills(&self) -> Vec<(String, u8)> {
        let mut shown: Vec<&QuotaItem> = self.items.iter().collect();
        shown.sort_by_key(|i| i.remaining.unwrap_or(100));
        shown.truncate(2);
        shown.into_iter().map(|i| (i.name.rsplit(" · ").next().unwrap_or(&i.name).to_string(), i.remaining.unwrap_or(100))).collect()
    }

    /// Chữ khi rê chuột: mỗi hạn mức một dòng (còn bao nhiêu, bao giờ reset), lỗi nếu có, cách làm mới.
    pub fn tooltip(&self, now: i64) -> String {
        let mut tip: Vec<String> = self
            .items
            .iter()
            .map(|i| {
                let left = i.remaining.map_or("?".to_string(), |r| format!("{r}%"));
                match i.reset.as_deref().map(|r| reset_label(r, now)) {
                    Some(r) => t!("agent.quota.line_reset", name = &i.name, left = left, reset = r),
                    None => t!("agent.quota.line", name = &i.name, left = left),
                }
            })
            .collect();
        if let Some(e) = &self.error {
            tip.push(t!("agent.quota.error", e = e));
        }
        tip.push(t!("agent.quota.refresh").to_string());
        tip.join("\n")
    }
}

/// Giờ reset (`@<giây Unix>` hoặc ISO 8601) thành "in 2h 5m"; không đọc được thì giữ nguyên chữ.
pub fn reset_label(raw: &str, now: i64) -> String {
    let at = raw.strip_prefix('@').and_then(|s| s.parse::<i64>().ok()).or_else(|| parse_iso_utc(raw));
    match at {
        Some(at) if at > now => {
            let mins = (at - now) / 60;
            let (d, h, m) = (mins / 1440, mins % 1440 / 60, mins % 60);
            if d > 0 {
                t!("agent.quota.in_days", d = d, h = h)
            } else if h > 0 {
                t!("agent.quota.in_hours", h = h, m = m)
            } else {
                t!("agent.quota.in_minutes", m = m.max(1))
            }
        }
        Some(_) => t!("agent.quota.reset_now").to_string(),
        None => raw.to_string(),
    }
}

/// `YYYY-MM-DDTHH:MM:SS(Z|±HH:MM)` → giây Unix (UTC). Không đúng dạng thì `None`.
fn parse_iso_utc(s: &str) -> Option<i64> {
    let s = s.trim();
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, h, mi) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?);
    let sec = num(17, 19).unwrap_or(0);
    let tail = s.get(19..).unwrap_or("").trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match tail.chars().next() {
        Some(sign @ ('+' | '-')) => {
            let oh: i64 = tail.get(1..3)?.parse().ok()?;
            let om: i64 = tail.get(4..6).and_then(|x| x.parse().ok()).unwrap_or(0);
            (oh * 3600 + om * 60) * if sign == '-' { -1 } else { 1 }
        }
        _ => 0,
    };
    // Số ngày từ 1970-01-01 (days_from_civil).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + sec - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_reset_time() {
        assert_eq!(parse_iso_utc("2023-11-14T22:13:20Z"), Some(1_700_000_000));
        assert_eq!(parse_iso_utc("2023-11-15T05:13:20+07:00"), Some(1_700_000_000));
        assert_eq!(parse_iso_utc("Nov 28"), None);
        assert_eq!(reset_label("@1700007500", 1_700_000_000), "in 2h 5m");
        assert_eq!(reset_label("@1", 1_700_000_000), "now");
    }

    #[test]
    fn pills_show_the_two_lowest() {
        let item = |name: &str, r: u8| QuotaItem { name: name.into(), remaining: Some(r), reset: None };
        let q = Quota { items: vec![item("Session · 5h", 88), item("Week · 7d", 12), item("Opus · 7d", 40)], ..Quota::default() };
        assert_eq!(q.pills(), vec![("7d".to_string(), 12), ("7d".to_string(), 40)]);
        assert!(q.tooltip(0).starts_with("Session · 5h: 88% left\n"));
        assert!(!q.wants(false, 10) || q.at == 0);
        assert!(Quota { at: 100, ..Quota::default() }.wants(false, 100 + FRESH_SECS));
        assert!(!Quota { at: 100, ..Quota::default() }.wants(false, 101));
    }
}
