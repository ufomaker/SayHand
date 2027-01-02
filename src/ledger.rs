//! Every API call is written to costs.jsonl; spending stops at the configured limits, if there are any.
use crate::config::{Budget, Price};
use anyhow::Result;
use chrono::{DateTime, Datelike, Timelike, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// GPT Live, by the minute.
pub const LIVE_PER_MIN: f64 = 0.05;

/// USD per 1M tokens, standard tier: input, cached input, cache write, output. None: the program does not know this model.
pub fn known(model: &str) -> Option<[f64; 4]> {
    known_at(model, Utc::now())
}

fn known_at(model: &str, now: DateTime<Utc>) -> Option<[f64; 4]> {
    Some(match model {
        m if m.contains("deepseek") => {
            let p = if m.contains("pro") { [0.66, 0.022, 0.66, 1.98] } else { [0.15, 0.003, 0.15, 0.6] };
            p.map(|v| if deepseek_is_busy(now) { 2.0 * v } else { v })
        }
        m if m.contains("terra") => [1.0, 0.05, 1.25, 5.0],
        m if m.contains("luna") => [0.1, 0.01, 0.125, 0.5],
        m if m.contains("6.2-sol") => [2.0, 0.1, 2.5, 10.0],
        m if m.contains("sol") => [8.0, 0.4, 10.0, 40.0],
        _ => return None,
    })
}

/// DeepSeek takes twice as much from 01:00 to 04:00 and from 06:00 to 10:00 UTC on working days. On public holidays in China it does not,
/// which nobody here knows: then this says too much.
pub fn deepseek_is_busy(t: DateTime<Utc>) -> bool {
    t.weekday().num_days_from_monday() < 5 && matches!(t.hour(), 1..4 | 6..10)
}

/// What the user wrote down counts first. A model nobody knows the price of is counted as the dearest one.
fn price(model: &str, own: &Price) -> [f64; 4] {
    if own.input > 0.0 || own.output > 0.0 {
        return [own.input, own.cached, own.written, own.output];
    }
    known(model).unwrap_or([8.0, 0.4, 10.0, 40.0])
}

fn tier_factor(tier: &str) -> f64 {
    if matches!(tier, "fast" | "priority") { 2.0 } else { 1.0 }
}

pub fn token_cost(model: &str, own: &Price, tier: &str, usage: &Value) -> f64 {
    // some say themselves what it has cost
    if let Some(usd) = usage["cost"].as_f64() {
        return usd;
    }
    let n = |v: &Value| v.as_f64().unwrap_or(0.0);
    let d = &usage["input_tokens_details"];
    let (cached, write) = (n(&d["cached_tokens"]), n(&d["cache_write_tokens"]));
    let p = price(model, own);
    let plain = n(&usage["input_tokens"]) - cached - write;
    (plain * p[0] + cached * p[1] + write * p[2] + n(&usage["output_tokens"]) * p[3]) / 1e6 * tier_factor(tier)
}

/// About 3700 input tokens with a screenshot, 500 without; used until the real usage arrives.
pub fn estimate(model: &str, own: &Price, tier: &str, images: usize) -> f64 {
    let p = price(model, own);
    ((500.0 + 3200.0 * images as f64) * p[0] + 40.0 * p[3]) / 1e6 * tier_factor(tier)
}

/// What questions to the model are booked as.
const MODEL: &str = "model";

struct Inner {
    file: File,
    total: f64,
    today: f64,
    day: String,
    held: f64,
    run: f64,
    /// Of this run, by what it was for.
    by: HashMap<String, f64>,
    /// What this run's requests on the ChatGPT plan would have cost with an API key.
    worth: f64,
}

impl Inner {
    /// On another day nothing has been spent yet. Asked before every look at a limit: once it is reached, nothing is booked any more that
    /// would show that the day is over.
    fn new_day(&mut self) {
        let day = today();
        if self.day != day {
            (self.day, self.today) = (day, 0.0);
        }
    }
}

#[derive(Clone)]
pub struct Ledger {
    inner: Arc<Mutex<Inner>>,
    budget: Budget,
    price: Price,
    /// Requests to the model are paid by the ChatGPT plan.
    plan: bool,
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// From this size on the days that are over are summed up.
const LARGE: u64 = 1 << 20;

/// Replace the entries of each past day by one line with their sum. The totals the limits rely on stay the same. Left alone while another
/// process has the ledger open.
fn sum_up(path: &Path, today: &str) -> Result<()> {
    let mut text = String::new();
    #[cfg(windows)]
    let mut file = {
        const SHARE_READ: u32 = 1;
        OpenOptions::new().read(true).share_mode(SHARE_READ).open(path)?
    };
    #[cfg(target_os = "macos")]
    let mut file = {
        let f = OpenOptions::new().read(true).open(path)?;
        if !crate::macos::crypto_bridge::try_flock(&f, true)? {
            anyhow::bail!("ledger is open in another process");
        }
        f
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut file = OpenOptions::new().read(true).open(path)?;
    file.read_to_string(&mut text)?;
    let (mut days, mut rest) = (std::collections::BTreeMap::<String, (f64, u64)>::new(), String::new());
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let day = v["at"].as_str().and_then(|a| a.get(..10)).unwrap_or("").to_string();
        if day.as_str() >= today {
            rest += l;
            rest.push('\n');
        } else {
            let d = days.entry(day).or_default();
            *d = (d.0 + v["usd"].as_f64().unwrap_or(0.0), d.1 + v["entries"].as_u64().unwrap_or(1));
        }
    }
    let sums: String = days.iter().map(|(day, (usd, n))| format!("{}\n", json!({"at": day, "kind": "day", "usd": usd, "entries": n}))).collect();
    let part = path.with_extension("part");
    std::fs::write(&part, sums + &rest)?;
    drop(file);
    // in one go: after a crash there is the old file or the new one
    Ok(std::fs::rename(&part, path)?)
}

impl Ledger {
    pub fn open(path: &Path, budget: Budget, price: Price) -> Result<Self> {
        let day = today();
        if path.metadata().is_ok_and(|m| m.len() > LARGE) {
            // it only takes more space if this does not work
            let _ = sum_up(path, &day);
        }
        let (mut total, mut spent_today) = (0.0, 0.0);
        if let Ok(s) = std::fs::read_to_string(path) {
            for v in s.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
                let usd = v["usd"].as_f64().unwrap_or(0.0);
                total += usd;
                if v["at"].as_str().is_some_and(|a| a.starts_with(&day)) {
                    spent_today += usd;
                }
            }
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        #[cfg(target_os = "macos")]
        let _ = crate::macos::crypto_bridge::try_flock(&file, false);
        let inner = Inner { file, total, today: spent_today, day, held: 0.0, run: 0.0, by: HashMap::new(), worth: 0.0 };
        Ok(Self { inner: Arc::new(Mutex::new(inner)), budget, price, plan: false })
    }

    pub fn on_plan(mut self, plan: bool) -> Self {
        self.plan = plan;
        self
    }

    pub fn charge(&self, kind: &str, usd: f64, info: Value) {
        let mut i = self.inner.lock().unwrap();
        i.new_day();
        i.total += usd;
        i.today += usd;
        i.run += usd;
        i.worth += info["worth"].as_f64().unwrap_or(0.0);
        *i.by.entry(kind.into()).or_default() += usd;
        let at = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f").to_string();
        let _ = writeln!(i.file, "{}", json!({"at": at, "kind": kind, "usd": usd, "info": info}));
    }

    /// Reserve money for a request that is about to start. None means a limit is reached.
    pub fn hold(&self, model: &str, tier: &str, images: usize) -> Option<Hold> {
        let est = if self.plan { 0.0 } else { estimate(model, &self.price, tier, images) };
        let mut i = self.inner.lock().unwrap();
        i.new_day();
        let over = |limit: f64, spent: f64| limit > 0.0 && spent + i.held + est > limit;
        if over(self.budget.daily_usd, i.today) || over(self.budget.total_usd, i.total) {
            return None;
        }
        i.held += est;
        drop(i);
        Some(Hold { ledger: self.clone(), est, settled: false, kind: MODEL })
    }

    pub fn exhausted(&self) -> bool {
        let mut i = self.inner.lock().unwrap();
        i.new_day();
        let b = &self.budget;
        (b.daily_usd > 0.0 && i.today >= b.daily_usd) || (b.total_usd > 0.0 && i.total >= b.total_usd)
    }

    /// What the model has cost in this run.
    pub fn model(&self) -> f64 {
        self.inner.lock().unwrap().by.get(MODEL).copied().unwrap_or(0.0)
    }

    /// What the plan has paid for in this run, at API prices.
    pub fn worth(&self) -> f64 {
        self.inner.lock().unwrap().worth
    }

    /// (this run, today, whole ledger)
    pub fn spent(&self) -> (f64, f64, f64) {
        let mut i = self.inner.lock().unwrap();
        i.new_day();
        (i.run, i.today, i.total)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub total_usd: f64,
    pub openai_usd: f64,
    pub deepseek_usd: f64,
    pub today_usd: f64,
    pub openai_today_usd: f64,
    pub deepseek_today_usd: f64,
    pub has_compacted_days: bool,
}

pub fn summary(path: &Path, since: Option<&str>, today: &str) -> Summary {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Summary::default();
    };
    let since = since.map(str::trim).filter(|s| !s.is_empty());
    let mut out = Summary::default();
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let day = v["at"].as_str().and_then(|a| a.get(..10)).unwrap_or("");
        if let Some(s) = since
            && day < s
        {
            continue;
        }
        let usd = v["usd"].as_f64().unwrap_or(0.0);
        if !usd.is_finite() {
            continue;
        }
        let is_day = v["kind"].as_str() == Some("day");
        if is_day {
            out.has_compacted_days = true;
        }
        let is_deepseek = v["info"]["model"].as_str().is_some_and(|m| m.to_ascii_lowercase().contains("deepseek"));
        out.total_usd += usd;
        if is_deepseek {
            out.deepseek_usd += usd;
        } else {
            out.openai_usd += usd;
        }
        if day == today {
            out.today_usd += usd;
            if is_deepseek {
                out.deepseek_today_usd += usd;
            } else {
                out.openai_today_usd += usd;
            }
        }
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UsageBucket {
    pub calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub thought_tokens: u64,
    pub audio_seconds: f64,
    pub api_usd: f64,
    pub plan_worth_usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ModelUsage {
    pub model: String,
    pub kind: String,
    pub calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub thought_tokens: u64,
    pub audio_seconds: f64,
    pub api_usd: f64,
    pub plan_worth_usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UsagePeriod {
    pub work: UsageBucket,
    pub voice: UsageBucket,
    pub total_api_usd: f64,
    pub total_plan_worth_usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UsageBreakdown {
    pub last5h: UsagePeriod,
    pub today: UsagePeriod,
    pub days7: UsagePeriod,
    pub all: UsagePeriod,
    pub by_model: Vec<ModelUsage>,
}

fn add_finite(dst: &mut f64, v: f64) {
    if v.is_finite() && v > 0.0 {
        *dst += v;
    }
}

fn record_period(p: &mut UsagePeriod, voice: bool, tokens: (u64, u64, u64, u64), secs: f64, api_usd: f64, worth: f64) {
    let b = if voice { &mut p.voice } else { &mut p.work };
    b.calls += 1;
    b.input_tokens += tokens.0;
    b.cached_tokens += tokens.1;
    b.output_tokens += tokens.2;
    b.thought_tokens += tokens.3;
    add_finite(&mut b.audio_seconds, secs);
    add_finite(&mut b.api_usd, api_usd);
    add_finite(&mut b.plan_worth_usd, worth);
    add_finite(&mut p.total_api_usd, api_usd);
    add_finite(&mut p.total_plan_worth_usd, worth);
}

fn parse_entry_time(raw: &str) -> Option<chrono::NaiveDateTime> {
    let s = raw.trim();
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S"))
        .ok()
}

pub fn summarize_usage(costs_path: &Path) -> UsageBreakdown {
    summarize_usage_at(costs_path, chrono::Local::now().naive_local())
}

pub fn summarize_usage_for_today(costs_path: &Path, today: &str) -> UsageBreakdown {
    if let Ok(date) = chrono::NaiveDate::parse_from_str(today.trim(), "%Y-%m-%d")
        && let Some(now) = date.and_hms_opt(23, 59, 59)
    {
        return summarize_usage_at(costs_path, now);
    }
    summarize_usage_with_cutoff(costs_path, today, None)
}

pub fn summarize_usage_at(costs_path: &Path, now: chrono::NaiveDateTime) -> UsageBreakdown {
    let today = now.format("%Y-%m-%d").to_string();
    summarize_usage_with_cutoff(costs_path, &today, Some(now))
}

fn summarize_usage_with_cutoff(costs_path: &Path, today: &str, now: Option<chrono::NaiveDateTime>) -> UsageBreakdown {
    let Ok(text) = std::fs::read_to_string(costs_path) else {
        return UsageBreakdown::default();
    };
    let since_7d = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.checked_sub_days(chrono::Days::new(6)))
        .map(|d| d.format("%Y-%m-%d").to_string());

    let mut out = UsageBreakdown::default();
    let mut models: BTreeMap<(String, String), ModelUsage> = BTreeMap::new();

    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let kind_raw = v["kind"].as_str().unwrap_or("model");
        if kind_raw == "day" {
            continue;
        }
        let is_voice = matches!(kind_raw, "transcribe" | "listener" | "live");
        let at_raw = v["at"].as_str().unwrap_or("");
        let day = at_raw.get(..10).unwrap_or("");
        let info = &v["info"];
        let usd = v["usd"].as_f64().unwrap_or(0.0);
        let worth = info["worth"].as_f64().or_else(|| v["worth"].as_f64()).unwrap_or(0.0);
        // Strictly separate API spend from ChatGPT subscription equivalent worth.
        let (api_usd, plan_worth_usd) = if worth > 0.0 && usd <= 0.0 { (0.0, worth) } else { (usd, worth) };

        let usage = if info["usage"].is_object() { &info["usage"] } else { &v["usage"] };
        let in_tok = usage["in"].as_u64().or_else(|| usage["input_tokens"].as_u64()).unwrap_or(0);
        let cached_tok = usage["cached"]
            .as_u64()
            .or_else(|| usage["input_tokens_details"]["cached_tokens"].as_u64())
            .unwrap_or(0);
        let out_tok = usage["out"].as_u64().or_else(|| usage["output_tokens"].as_u64()).unwrap_or(0);
        let thought_tok = usage["thought"]
            .as_u64()
            .or_else(|| usage["output_tokens_details"]["reasoning_tokens"].as_u64())
            .unwrap_or(0);
        let secs = info["seconds"]
            .as_f64()
            .or_else(|| info["session_seconds"].as_f64())
            .or_else(|| v["seconds"].as_f64())
            .unwrap_or(0.0);
        let model = info["model"]
            .as_str()
            .or_else(|| v["model"].as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(if is_voice { "voice" } else { "unknown" })
            .to_string();

        let tokens = (in_tok, cached_tok, out_tok, thought_tok);
        record_period(&mut out.all, is_voice, tokens, secs, api_usd, plan_worth_usd);
        if let Some(now_ts) = now
            && let Some(entry_ts) = parse_entry_time(at_raw)
            && entry_ts <= now_ts
            && now_ts.signed_duration_since(entry_ts) <= chrono::Duration::hours(5)
        {
            record_period(&mut out.last5h, is_voice, tokens, secs, api_usd, plan_worth_usd);
        }
        if day == today {
            record_period(&mut out.today, is_voice, tokens, secs, api_usd, plan_worth_usd);
        }
        if let Some(s) = &since_7d
            && day >= s.as_str()
            && day <= today
        {
            record_period(&mut out.days7, is_voice, tokens, secs, api_usd, plan_worth_usd);
        }

        let bucket_kind = if is_voice { "voice" } else { "work" }.to_string();
        let entry = models.entry((model.clone(), bucket_kind.clone())).or_insert_with(|| ModelUsage {
            model,
            kind: bucket_kind,
            ..Default::default()
        });
        entry.calls += 1;
        entry.input_tokens += in_tok;
        entry.cached_tokens += cached_tok;
        entry.output_tokens += out_tok;
        entry.thought_tokens += thought_tok;
        add_finite(&mut entry.audio_seconds, secs);
        add_finite(&mut entry.api_usd, api_usd);
        add_finite(&mut entry.plan_worth_usd, plan_worth_usd);
    }

    let mut by_model: Vec<ModelUsage> = models.into_values().collect();
    by_model.sort_by(|a, b| {
        (b.api_usd + b.plan_worth_usd)
            .total_cmp(&(a.api_usd + a.plan_worth_usd))
            .then_with(|| b.calls.cmp(&a.calls))
    });
    by_model.truncate(12);
    out.by_model = by_model;
    out
}

#[cfg(test)]
pub fn sum_up_for_test(path: &Path, today: &str) -> Result<()> {
    sum_up(path, today)
}

/// Dropping an unsettled hold (request cancelled midway) books the estimate, so cancelled calls are never free.
pub struct Hold {
    ledger: Ledger,
    est: f64,
    settled: bool,
    kind: &'static str,
}

impl Hold {
    /// For a request that comes out of this one.
    pub fn another(&self, model: &str, tier: &str, images: usize) -> Option<Hold> {
        self.ledger.hold(model, tier, images)
    }

    pub fn settle(mut self, usd: f64, info: Value) {
        self.settled = true;
        self.ledger.inner.lock().unwrap().held -= self.est;
        self.ledger.charge(self.kind, usd, info);
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if !self.settled {
            self.ledger.inner.lock().unwrap().held -= self.est;
            self.ledger.charge(self.kind, self.est, json!({"cancelled": true, "estimated": true}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_formula() {
        let u = json!({"input_tokens": 3000, "output_tokens": 100,
            "input_tokens_details": {"cached_tokens": 1000, "cache_write_tokens": 0}});
        let std = token_cost("gpt-6.1-terra", &Price::default(), "default", &u);
        assert!((std - (2000.0 + 50.0 + 500.0) / 1e6).abs() < 1e-12);
        assert!((token_cost("gpt-6.1-terra", &Price::default(), "fast", &u) - 2.0 * std).abs() < 1e-12);
        let own = Price { input: 2.0, cached: 1.0, written: 0.0, output: 10.0 };
        assert!((token_cost("somebody-else", &own, "default", &u) - (4000.0 + 1000.0 + 1000.0) / 1e6).abs() < 1e-12);
        assert_eq!(known("gpt-6.2-sol"), Some([2.0, 0.1, 2.5, 10.0]));
        assert!(known("gpt-6.1-sol").is_some() && known("somebody-else").is_none());
    }

    #[test]
    fn deepseek_takes_twice_as_much_at_busy_times() {
        let at = |s: &str| known_at("deepseek-flash", s.parse().unwrap()).unwrap();
        assert_eq!(at("2026-12-24T00:59:59Z"), [0.15, 0.003, 0.15, 0.6]);
        assert_eq!(at("2026-12-24T01:00:00Z"), [0.3, 0.006, 0.3, 1.2]);
        assert_eq!(at("2026-12-24T09:59:59Z")[0], 0.3);
        assert_eq!((at("2026-12-24T05:00:00Z")[0], at("2026-12-26T02:00:00Z")[0]), (0.15, 0.15), "in between, and on a Saturday");
        assert_eq!(known_at("deepseek-v4-pro", "2026-12-24T12:00:00Z".parse().unwrap()).unwrap()[3], 1.98);
    }

    #[test]
    fn limit_counts_running_and_cancelled_requests() {
        let p = std::env::temp_dir().join(format!("sayhand-ledger-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let one = estimate("gpt-6.1-terra", &Price::default(), "fast", 1);
        let l = Ledger::open(&p, Budget { daily_usd: one * 2.5, total_usd: 0.0, ..Default::default() }, Price::default()).unwrap();
        let a = l.hold("gpt-6.1-terra", "fast", 1).unwrap();
        let b = l.hold("gpt-6.1-terra", "fast", 1).unwrap();
        assert!(l.hold("gpt-6.1-terra", "fast", 1).is_none());
        a.settle(0.0, json!({}));
        drop(b);
        assert!((l.spent().0 - one).abs() < 1e-12);
        l.charge("transcribe", 1.0, json!({}));
        assert!((l.model() - one).abs() < 1e-12, "without what the listener cost");
        let again = Ledger::open(&p, Budget { daily_usd: one, total_usd: 0.0, ..Default::default() }, Price::default()).unwrap();
        assert!(again.exhausted());
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn the_limit_of_a_day_ends_with_the_day() {
        let p = std::env::temp_dir().join(format!("sayhand-ledger-midnight-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let l = Ledger::open(&p, Budget { daily_usd: 1.0, total_usd: 0.0, ..Default::default() }, Price::default()).unwrap();
        l.charge("model", 2.0, json!({}));
        let yesterday = || l.inner.lock().unwrap().day = "2026-01-01".into();
        assert!(l.exhausted() && l.hold("gpt-6.1-terra", "fast", 1).is_none());
        yesterday();
        assert!(!l.exhausted());
        // whoever asks first
        l.inner.lock().unwrap().today = 2.0;
        yesterday();
        drop(l.hold("gpt-6.1-terra", "fast", 1).expect("it is another day"));
        l.inner.lock().unwrap().today = 2.0;
        yesterday();
        assert_eq!(l.spent().1, 0.0);
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn requests_on_the_plan_cost_nothing_but_are_written_down() {
        let p = std::env::temp_dir().join(format!("sayhand-ledger-plan-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let l = Ledger::open(&p, Budget { daily_usd: 0.001, total_usd: 0.0, ..Default::default() }, Price::default()).unwrap().on_plan(true);
        let (a, b) = (l.hold("gpt-6.1-terra", "fast", 1).unwrap(), l.hold("gpt-6.1-terra", "fast", 1).unwrap());
        a.settle(0.0, json!({"worth": 0.007}));
        drop(b);
        assert_eq!((l.spent().0, l.worth()), (0.0, 0.007));
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 2);
        // the speech model still costs money, and its limit still counts
        l.charge("listener", 0.05, json!({}));
        assert!(l.exhausted());
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn past_days_are_summed_up_without_changing_the_totals() {
        let p = std::env::temp_dir().join(format!("sayhand-ledger-days-{}.jsonl", std::process::id()));
        let line = |at: &str, usd: f64| format!("{}\n", json!({"at": at, "kind": "model", "usd": usd, "info": {}}));
        let now = format!("{}T00:00:01.000", today());
        let text = [line("2026-01-01T10:00:00.000", 0.5), line("2026-01-01T11:00:00.000", 0.25), line("2026-01-02T10:00:00.000", 1.0), line(&now, 2.0)].concat();
        std::fs::write(&p, &text).unwrap();
        let open = || Ledger::open(&p, Budget::default(), Price::default()).unwrap();
        let l = open();
        assert!(sum_up(&p, &today()).is_err(), "somebody is writing to it");
        assert_eq!((l.spent(), std::fs::read_to_string(&p).unwrap()), ((0.0, 2.0, 3.75), text));
        drop(l);
        for _ in 0..2 {
            sum_up(&p, &today()).unwrap();
            assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 3);
            assert_eq!(open().spent(), (0.0, 2.0, 3.75));
        }
        assert!(std::fs::read_to_string(&p).unwrap().contains("\"entries\":2"));
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn summarize_usage_splits_work_voice_api_and_plan_worth() {
        let p = std::env::temp_dir().join(format!("sayhand-ledger-usage-{}.jsonl", std::process::id()));
        let rows = [
            // ChatGPT subscription Responses API usage format (with worth, usd=0)
            json!({
                "at": "2027-01-01T18:17:50.707",
                "kind": "model",
                "usd": 0.0,
                "info": {
                    "model": "gpt-6.1-terra",
                    "usage": { "in": 7387, "cached": 5504, "out": 41, "thought": 12 },
                    "worth": 0.0047
                }
            }).to_string(),
            // OpenAI Attribution/Responses token names on same day
            json!({
                "at": "2027-01-01T18:18:25.716",
                "kind": "model",
                "usd": 0.0,
                "info": {
                    "model": "gpt-6.1-terra",
                    "usage": {
                        "input_tokens": 208,
                        "input_tokens_details": { "cached_tokens": 100 },
                        "output_tokens": 15,
                        "output_tokens_details": { "reasoning_tokens": 3 }
                    },
                    "worth": 0.0003
                }
            }).to_string(),
            // DeepSeek ASR transcribe row today
            json!({
                "at": "2027-01-01T19:00:00.000",
                "kind": "transcribe",
                "usd": 0.0009,
                "info": { "model": "deepseek-asr", "seconds": 5.5 }
            }).to_string(),
            // Previous day within 7 days: API billed execution
            json!({
                "at": "2026-12-28T10:00:00.000",
                "kind": "model",
                "usd": 0.12,
                "info": { "model": "deepseek-chat", "usage": { "in": 1000, "cached": 200, "out": 80 } }
            }).to_string(),
            // Older than 7 days: listener row
            json!({
                "at": "2026-12-20T10:00:00.000",
                "kind": "listener",
                "usd": 0.05,
                "info": { "model": "gpt-live-1.2", "seconds": 10.0 }
            }).to_string(),
            // Malformed & day summary rows must be ignored safely
            "{not-json".to_string(),
            json!({ "at": "2026-12-20", "kind": "day", "usd": 99.0, "info": { "entries": 5 } }).to_string(),
        ];
        std::fs::write(&p, rows.join("\n")).unwrap();
        let u = summarize_usage_for_today(&p, "2027-01-01");
        let _ = std::fs::remove_file(&p);

        assert_eq!(u.today.work.calls, 2);
        assert_eq!(u.today.work.input_tokens, 7595);
        assert_eq!(u.today.work.cached_tokens, 5604);
        assert_eq!(u.today.work.output_tokens, 56);
        assert_eq!(u.today.work.thought_tokens, 15);
        assert_eq!(u.today.work.api_usd, 0.0);
        assert!((u.today.work.plan_worth_usd - 0.005).abs() < 1e-9);

        assert_eq!(u.today.voice.calls, 1);
        assert!((u.today.voice.audio_seconds - 5.5).abs() < 1e-9);
        assert!((u.today.voice.api_usd - 0.0009).abs() < 1e-9);
        assert_eq!(u.today.voice.plan_worth_usd, 0.0);

        assert_eq!(u.days7.work.calls, 3);
        assert!((u.days7.total_api_usd - 0.1209).abs() < 1e-9);
        assert!((u.days7.total_plan_worth_usd - 0.005).abs() < 1e-9);

        assert_eq!(u.all.voice.calls, 2);
        assert!((u.all.voice.audio_seconds - 15.5).abs() < 1e-9);
        assert!((u.all.total_api_usd - 0.1709).abs() < 1e-9);
        assert_eq!(u.by_model.len(), 4);
    }

    #[test]
    fn summarize_usage_at_tracks_rolling_5h_window_and_separates_plan_worth() {
        let p = std::env::temp_dir().join(format!("sayhand-ledger-5h-{}.jsonl", std::process::id()));
        let now = chrono::NaiveDateTime::parse_from_str("2027-01-02T01:30:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        let rows = [
            // 5h01m before now -> excluded from last5h
            json!({
                "at": "2027-01-01T20:29:00.000",
                "kind": "model",
                "usd": 0.0,
                "info": { "model": "gpt-6.1-terra", "usage": { "in": 1000, "out": 50 }, "worth": 0.01 }
            }).to_string(),
            // 4h59m before now (previous calendar day!) -> included in last5h
            json!({
                "at": "2027-01-01T20:31:00.123",
                "kind": "model",
                "usd": 0.0,
                "info": { "model": "gpt-6.1-terra", "usage": { "in": 2000, "out": 60 }, "worth": 0.02 }
            }).to_string(),
            // Cross-midnight 2h before now (no fractional seconds) -> included in last5h
            json!({
                "at": "2027-01-01T23:30:00",
                "kind": "transcribe",
                "usd": 0.003,
                "info": { "model": "deepseek-asr", "seconds": 4.0 }
            }).to_string(),
            // Future timestamp -> excluded from last5h
            json!({
                "at": "2027-01-02T02:00:00.000",
                "kind": "model",
                "usd": 0.5,
                "info": { "model": "deepseek-chat", "usage": { "in": 500, "out": 20 } }
            }).to_string(),
            // Legacy day summary -> skipped
            json!({ "at": "2027-01-02", "kind": "day", "usd": 10.0, "info": {} }).to_string(),
        ];
        std::fs::write(&p, rows.join("\n")).unwrap();
        let u = summarize_usage_at(&p, now);
        let _ = std::fs::remove_file(&p);

        assert_eq!(u.last5h.work.calls, 1);
        assert_eq!(u.last5h.work.input_tokens, 2000);
        assert_eq!(u.last5h.work.output_tokens, 60);
        assert_eq!(u.last5h.work.api_usd, 0.0);
        assert!((u.last5h.work.plan_worth_usd - 0.02).abs() < 1e-9);
        assert_eq!(u.last5h.voice.calls, 1);
        assert!((u.last5h.voice.audio_seconds - 4.0).abs() < 1e-9);
        assert!((u.last5h.total_api_usd - 0.003).abs() < 1e-9);
        assert!((u.last5h.total_plan_worth_usd - 0.02).abs() < 1e-9);
        // Today only sees 2027-01-02 (future entry still in calendar day), not 2027-01-01
        assert_eq!(u.today.voice.calls, 0);
        assert_eq!(u.today.work.calls, 1);
        assert!((u.today.total_api_usd - 0.5).abs() < 1e-9);
        assert_eq!(u.today.total_plan_worth_usd, 0.0);
    }
}
