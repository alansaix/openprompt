//! Automatic routing leftovers; Agent Mode now fails over in session.rs.
//!
//! "Automatic" used to mean "the first agent in a fixed table". It now weighs,
//! per sub-task: how well an agent fits the kind of work, how much quota it has
//! left, what it costs, and whether it already carried work this run.
#![allow(dead_code)]

/// How demanding a sub-task looks: 1 light, 2 normal, 3 heavy.
pub fn complexity(kind: &str, text: &str) -> u8 {
    let t = text.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&[
        "architect",
        "refactor",
        "migrat",
        "redesign",
        "security",
        "concurren",
        "race condition",
        "performance",
        "whole codebase",
        "entire codebase",
        "across the codebase",
        "complex",
        "algorithm",
        "protocol",
        "rewrite",
        "distributed",
    ]) {
        return 3;
    }
    if has(&[
        "typo",
        "rename",
        "comment",
        "readme",
        "small",
        "minor",
        "one-line",
        "one line",
        "tweak",
        "bump",
        "wording",
        "label",
        "changelog",
        "spelling",
    ]) && t.chars().count() < 600
    {
        return 1;
    }
    match kind {
        "docs" => 1,
        _ if t.chars().count() > 1500 => 3,
        _ => 2,
    }
}

/// Rough cost tier of a model from its id or label: 1 economy, 2 standard,
/// 3 premium. `None` when the name says nothing (`auto`, `default`).
pub fn model_tier(name: &str) -> Option<u8> {
    let n = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&[
        "haiku", "flash", "mini", "nano", "micro", "lite", "-low", " low", "fast", "small",
        "titan", "-8b", "-3b", "-1b", " 8b", " 3b", " 1b",
    ]) {
        return Some(1);
    }
    if has(&[
        "opus",
        "ultra",
        "o3",
        "o1",
        "-pro",
        " pro",
        "thinking-high",
        "-high",
        " high",
        "max",
        "premier",
        "large",
        "405b",
        "-r1",
        " r1",
        "reasoner",
    ]) {
        return Some(3);
    }
    if has(&[
        "sonnet", "codex", "gpt", "gemini", "qwen", "nova", "deepseek", "kimi", "medium", "grok",
        "llama", "mistral", "composer",
    ]) {
        return Some(2);
    }
    None
}

/// The model to run a sub-task of `complexity` on, out of what the agent
/// offers. `None` keeps the agent's own default - cheaper than a wrong guess.
pub fn pick_model(models: &[(String, String)], complexity: u8) -> Option<String> {
    let tier_of = |(id, label): &(String, String)| model_tier(id).or_else(|| model_tier(label));
    // Exact tier first; a heavy task may step down one tier rather than default.
    let wanted: &[u8] = match complexity {
        3 => &[3, 2],
        1 => &[1],
        _ => &[2],
    };
    for want in wanted {
        if let Some((id, _)) = models.iter().find(|m| tier_of(m) == Some(*want)) {
            return Some(id.clone());
        }
    }
    None
}

/// [`pick_model`] for a metered agent: the exact tier, else the nearest one,
/// cheaper first - a heavy task takes the standard model rather than nothing,
/// and a light task that finds no economy model still avoids the premium one.
pub fn pick_model_thrifty(models: &[(String, String)], complexity: u8) -> Option<String> {
    let tier_of = |(id, label): &(String, String)| model_tier(id).or_else(|| model_tier(label));
    let wanted: &[u8] = match complexity {
        3 => &[3, 2, 1],
        1 => &[1, 2, 3],
        _ => &[2, 1, 3],
    };
    for want in wanted {
        if let Some((id, _)) = models.iter().find(|m| tier_of(m) == Some(*want)) {
            return Some(id.clone());
        }
    }
    None
}

/// One agent's standing for a sub-task, for [`score`].
pub struct Candidate {
    /// Position in the kind's preference table; 0 is the best fit. `None` for
    /// an agent the table does not rank (the hosted one) - a middling fit.
    pub route_pos: Option<usize>,
    /// Quota left on the tightest hard window, 0–100. `None` when unknown.
    pub headroom: Option<f64>,
    /// Billed against the OpenPrompt allowance rather than the user's own plan.
    pub metered: bool,
    /// The user asked for this one first ("Prioritize OpenPrompt").
    pub preferred: bool,
    /// Sub-tasks already carried this run.
    pub used: usize,
    /// Share of the recent pipeline calls (last day) that went to this agent,
    /// 0–1, across everything connected. `None` when too few to say.
    pub share: Option<f64>,
    /// Agents in the running for this step - the fair share is `1 / peers`.
    pub peers: usize,
    /// Steered around after a recent limit error.
    pub cooling: bool,
}

/// Points per recent-share point above the fair share. With three agents
/// connected, one that carried every call lately loses about 50 - more than
/// the whole fit range - so the next step goes elsewhere.
const BALANCE_WEIGHT: f64 = 80.0;

/// Points below which a preferred agent stops being preferred: near the end of
/// its quota it should yield to a fresh one, not burn the rest.
const PREFER_MIN_HEADROOM: f64 = 25.0;

/// Higher is better. Every term is a distinct reason to pick or skip.
pub fn score(c: &Candidate, complexity: u8) -> i32 {
    // Fit for the kind: 40, 30, 20, 10, 0 down the preference table. An agent
    // with no place in the table (the hosted one) is a middling fit for anything.
    let fit = c
        .route_pos
        .map(|p| 40_i32.saturating_sub(10 * p as i32).max(0))
        .unwrap_or(20);
    // Headroom: 0–20 points. Unknown quota is neither a plus nor a minus.
    let room = match c.headroom {
        Some(h) => (h.clamp(0.0, 100.0) / 5.0) as i32,
        None => 12,
    };
    // Cost: metered tokens count against a pool; a heavy task spends more of it.
    let cost = if c.metered {
        -(6 + 4 * complexity as i32)
    } else {
        0
    };
    // The user's stated preference goes first while it has quota to give - but
    // once it has carried a step, spreading the rest keeps every connected tool
    // in use rather than one metered pool.
    let prefer = if c.preferred && c.headroom.is_none_or(|h| h >= PREFER_MIN_HEADROOM) {
        40
    } else {
        0
    };
    // Spread within the run: each step already carried costs more, so a run of
    // several steps rotates through the connected agents rather than queueing
    // on the first in the table.
    let spread = -15 * c.used.min(3) as i32;
    // Balance across runs: an agent that has been taking more than its share of
    // recent calls yields, so no one provider's quota is drained while the
    // others sit idle. At or below the fair share there is no penalty.
    let balance = match (c.share, c.peers) {
        (Some(share), peers) if peers > 1 => {
            let fair = 1.0 / peers as f64;
            -(((share - fair).max(0.0)) * BALANCE_WEIGHT) as i32
        }
        _ => 0,
    };
    let cool = if c.cooling { -30 } else { 0 };
    fit + room + cost + prefer + spread + balance + cool
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complexity_reads_the_ask() {
        assert_eq!(complexity("code", "fix the typo in the button label"), 1);
        assert_eq!(complexity("code", "add a login form"), 2);
        assert_eq!(
            complexity("code", "refactor the auth module for concurrency"),
            3
        );
        assert_eq!(complexity("docs", "describe the setup steps"), 1);
        assert_eq!(complexity("code", &"x".repeat(2000)), 3);
    }

    #[test]
    fn model_tiers_from_names() {
        assert_eq!(model_tier("claude-haiku-4-5"), Some(1));
        assert_eq!(
            model_tier("gemini-3.6-flash-high"),
            Some(1),
            "flash is economy even at high"
        );
        assert_eq!(model_tier("claude-sonnet-4-6"), Some(2));
        assert_eq!(model_tier("claude-opus-5-thinking-high"), Some(3));
        assert_eq!(model_tier("gpt-5.6-sol-medium"), Some(2));
        assert_eq!(model_tier("nova-pro"), Some(3));
        assert_eq!(model_tier("auto"), None);
    }

    #[test]
    fn model_pick_matches_complexity_or_keeps_default() {
        let models = vec![
            ("auto".to_string(), "Auto".to_string()),
            ("opus".to_string(), "Opus".to_string()),
            ("sonnet".to_string(), "Sonnet".to_string()),
            ("haiku".to_string(), "Haiku".to_string()),
        ];
        assert_eq!(pick_model(&models, 1).as_deref(), Some("haiku"));
        assert_eq!(pick_model(&models, 2).as_deref(), Some("sonnet"));
        assert_eq!(pick_model(&models, 3).as_deref(), Some("opus"));
        // no economy model offered: keep the default rather than pay for more
        let big = vec![("opus".to_string(), "Opus".to_string())];
        assert_eq!(pick_model(&big, 1), None);
        // heavy task, no premium model: the standard one is the next best
        let mid = vec![("sonnet".to_string(), "Sonnet".to_string())];
        assert_eq!(pick_model(&mid, 3).as_deref(), Some("sonnet"));
        assert_eq!(pick_model(&[], 2), None);
    }

    #[test]
    fn thrifty_pick_steps_down_before_up() {
        let m = |ids: &[&str]| -> Vec<(String, String)> {
            ids.iter().map(|i| (i.to_string(), i.to_string())).collect()
        };
        // Bedrock catalog shapes
        assert_eq!(model_tier("amazon.nova-micro-v1:0"), Some(1));
        assert_eq!(model_tier("nova-premier"), Some(3));
        assert_eq!(model_tier("meta.llama3-1-8b-instruct"), Some(1));
        assert_eq!(model_tier("meta.llama3-1-405b-instruct"), Some(3));
        assert_eq!(model_tier("mistral-large-2407"), Some(3));
        assert_eq!(model_tier("deepseek-r1"), Some(3));
        let all = m(&["claude-opus-4-6", "claude-sonnet-4-6", "nova-lite"]);
        assert_eq!(pick_model_thrifty(&all, 1).as_deref(), Some("nova-lite"));
        assert_eq!(
            pick_model_thrifty(&all, 2).as_deref(),
            Some("claude-sonnet-4-6")
        );
        assert_eq!(
            pick_model_thrifty(&all, 3).as_deref(),
            Some("claude-opus-4-6")
        );
        // no economy model: a light task takes the standard one, never the premium
        let no_cheap = m(&["claude-opus-4-6", "claude-sonnet-4-6"]);
        assert_eq!(
            pick_model_thrifty(&no_cheap, 1).as_deref(),
            Some("claude-sonnet-4-6")
        );
        // only a premium model: it is still better than nothing for a heavy task
        assert_eq!(
            pick_model_thrifty(&m(&["claude-opus-4-6"]), 3).as_deref(),
            Some("claude-opus-4-6")
        );
        assert_eq!(pick_model_thrifty(&[], 2), None);
    }

    fn cand(_id: &'static str) -> Candidate {
        Candidate {
            route_pos: Some(0),
            headroom: None,
            metered: false,
            preferred: false,
            used: 0,
            share: None,
            peers: 3,
            cooling: false,
        }
    }

    #[test]
    fn score_weighs_fit_quota_cost_and_preference() {
        let best = cand("a");
        let mut second = cand("b");
        second.route_pos = Some(1);
        assert!(
            score(&best, 2) > score(&second, 2),
            "fit decides between equals"
        );

        // …but a near-empty quota loses to a full one a step down the table
        let mut drained = cand("a");
        drained.headroom = Some(3.0);
        let mut fresh = cand("b");
        fresh.route_pos = Some(1);
        fresh.headroom = Some(100.0);
        assert!(score(&fresh, 2) > score(&drained, 2));

        // a metered hosted agent loses to a free CLI that fits at all…
        let mut hosted = cand("openprompt");
        hosted.route_pos = None;
        hosted.metered = true;
        assert!(score(&best, 2) > score(&hosted, 2));
        let mut last = cand("z");
        last.route_pos = Some(3);
        assert!(
            score(&last, 2) > score(&hosted, 2),
            "a free CLI beats metered tokens"
        );
        // …and still runs when nothing else is connected (a positive score)
        assert!(score(&hosted, 3) > 0);
        // …unless the user prefers it and it has quota
        hosted.preferred = true;
        assert!(score(&hosted, 2) > score(&best, 2));
        // and that preference yields once the pool is nearly spent
        hosted.headroom = Some(10.0);
        assert!(
            score(&best, 2) > score(&hosted, 2),
            "preference yields at low headroom"
        );

        // spreading: one already used loses to the next in the table, and a
        // second step on it costs more than the first
        let mut used = cand("a");
        used.used = 1;
        assert!(score(&second, 2) > score(&used, 2));
        let mut twice = cand("a");
        twice.used = 2;
        assert!(score(&used, 2) > score(&twice, 2));

        // balance: the agent that took every recent call yields to the next in
        // the table even though it fits best…
        let mut hog = cand("a");
        hog.share = Some(1.0);
        assert!(score(&second, 2) > score(&hog, 2), "a hog yields");
        // …an agent at its fair share is not penalised at all…
        let mut fair = cand("a");
        fair.share = Some(1.0 / 3.0);
        assert_eq!(score(&fair, 2), score(&best, 2));
        // …and with one agent connected there is nobody to balance against.
        let mut alone = cand("a");
        alone.share = Some(1.0);
        alone.peers = 1;
        assert_eq!(score(&alone, 2), score(&best, 2));
        // heavier tasks cost more on a metered pool
        let mut light = cand("openprompt");
        light.metered = true;
        assert!(score(&light, 1) > score(&light, 3));
    }
}
