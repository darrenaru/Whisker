//! Every pill the island can show, and the agents behind them — port of
//! Coucou's core/pills.ts and island/agents.ts (MIT, see THIRD-PARTY-LICENSES.md). Pill IDs
//! are contract values (settings, hook routing): they never change.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Workspace,
    Agent,
    Ai,
    Service,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    ClaudeCode,
    Service,
    Agent,
}

#[derive(Debug, Clone, Copy)]
pub struct PillDef {
    pub id: &'static str,
    pub name: &'static str,
    pub color: &'static str,
    pub category: Category,
    pub source: Source,
}

const fn p(id: &'static str, name: &'static str, color: &'static str, category: Category, source: Source) -> PillDef {
    PillDef { id, name, color, category, source }
}

use Category::*;
use Source as S;

pub const CATALOG: &[PillDef] = &[
    // ── Where you code
    p("integration_claude", "Claude Code", "#F5F6F8", Workspace, S::ClaudeCode),
    p("agent_cursor", "Cursor", "#C0C4CC", Workspace, S::Agent),
    p("agent_antigravity", "Antigravity", "#E879F9", Workspace, S::Agent),
    p("agent_codex", "Codex", "#2DD4BF", Workspace, S::Agent),
    // ── Agents
    p("agent_gemini", "Gemini CLI", "#8AB4F8", Agent, S::Agent),
    p("agent_copilot", "Copilot CLI", "#818CF8", Agent, S::Agent),
    p("agent_muse", "Muse Code", "#38BDF8", Agent, S::Agent),
    p("agent_opencode", "OpenCode", "#4ADE80", Agent, S::Agent),
    p("agent_amp", "Amp", "#F59E0B", Agent, S::Agent),
    p("agent_hermes", "Hermes", "#C084FC", Agent, S::Agent),
    p("agent_claude-desktop", "Claude Desktop", "#D97757", Agent, S::Agent),
    // ── AI for the chat
    p("ai_anthropic", "Anthropic", "#E07950", Ai, S::Service),
    p("ai_google", "Google AI", "#4285F4", Ai, S::Service),
    p("ai_openai", "OpenAI", "#10A37F", Ai, S::Service),
    p("ai_ollama", "Ollama", "#FACC15", Ai, S::Service),
    p("ai_lmstudio", "LM Studio", "#A3E635", Ai, S::Service),
    // ── Services
    p("integration_resend", "Resend", "#22C55E", Service, S::Service),
    p("integration_n8n", "n8n", "#F29B38", Service, S::Service),
    p("integration_vercel", "Vercel", "#7C5CFF", Service, S::Service),
    p("integration_github", "GitHub", "#F4505E", Service, S::Service),
    p("integration_gitlab", "GitLab", "#FC6D26", Service, S::Service),
    p("integration_gitea", "Gitea", "#609926", Service, S::Service),
    p("integration_notion", "Notion", "#8C8C8C", Service, S::Service),
    p("integration_calcom", "Cal.com", "#C9956A", Service, S::Service),
    p("integration_stripe", "Stripe", "#0570DE", Service, S::Service),
    p("integration_spotify", "Spotify", "#1DB954", Service, S::Service),
    p("integration_mail", "Mail", "#2F8CFF", Service, S::Service),
    p("integration_whatsapp", "WhatsApp", "#25D366", Service, S::Service),
    p("integration_yandex_music", "Yandex Music", "#FFEE00", Service, S::Service),
];

pub const DEFAULT_MAIN_PILL: &str = "integration_claude";
pub const CLAUDE_ID: &str = "integration_claude";
pub const CURSOR_ID: &str = "agent_cursor";
/// How many declared pills may sit next to the main one.
pub const MAX_DECLARED: usize = 4;

pub fn def(id: &str) -> Option<&'static PillDef> {
    CATALOG.iter().find(|p| p.id == id)
}

/// Workspace tools that can be the main pill.
pub fn main_choices() -> impl Iterator<Item = &'static PillDef> {
    CATALOG.iter().filter(|p| p.category == Workspace)
}

/// Next to the name in a live session's card.
pub fn session_subtitle(id: &str) -> &'static str {
    match id {
        "integration_claude" => "Claude Code",
        "agent_cursor" => "Cursor",
        "agent_codex" => "Codex",
        "agent_hermes" => "Hermes",
        "agent_claude-desktop" => "Claude Desktop",
        _ => "Agent",
    }
}

/// The declared pills as they may be used: a main pill this build runs (else
/// the default), declared pills from the catalog, no duplicates, never the
/// main pill, at most MAX_DECLARED.
pub fn sanitize(main: &str, declared: &[String]) -> (String, Vec<String>) {
    let main = if main_choices().any(|p| p.id == main) { main.to_string() } else { DEFAULT_MAIN_PILL.to_string() };
    let mut out: Vec<String> = vec![];
    for id in declared {
        if *id != main && def(id).is_some() && !out.contains(id) && out.len() < MAX_DECLARED {
            out.push(id.clone());
        }
    }
    (main, out)
}

/// Main pill first, then pills from outside the catalog, then catalog order.
pub fn order_rank(id: &str, main: &str) -> i64 {
    if id == main {
        -2
    } else {
        CATALOG.iter().position(|p| p.id == id).map_or(-1, |i| i as i64)
    }
}

// ── Agents (island/agents.ts) ────────────────────────────────────────────────

/// Agents other than Claude Code: (tag, name, colour).
pub const KNOWN_AGENTS: &[(&str, &str, &str)] = &[
    ("cursor", "Cursor", "#C0C4CC"),
    ("antigravity", "Antigravity", "#E879F9"),
    ("codex", "Codex", "#2DD4BF"),
    ("gemini", "Gemini CLI", "#8AB4F8"),
    ("copilot", "Copilot CLI", "#818CF8"),
    ("muse", "Muse Code", "#38BDF8"),
    ("opencode", "OpenCode", "#4ADE80"),
    ("amp", "Amp", "#F59E0B"),
    ("hermes", "Hermes", "#C084FC"),
    ("claude-desktop", "Claude Desktop", "#D97757"),
];

/// Agents whose permission requests get an Allow / Deny card. Must match
/// `takes_decisions` in whisker-hook (reply.rs).
pub const APPROVAL_AGENTS: &[&str] = &["codex", "copilot", "muse", "claude-desktop", "opencode"];

pub const AGY_CARD_KIND: &str = "agy_pre_tool";

/// Whether the island shows a card for this agent's permission request.
pub fn takes_card(agent: Option<&str>, kind: Option<&str>) -> bool {
    match agent {
        None => true,
        Some(a) if APPROVAL_AGENTS.contains(&a) => true,
        Some(a) => a == "antigravity" && kind == Some(AGY_CARD_KIND),
    }
}

/// A valid agent tag: lowercase letters, digits and hyphens, ≤ 24 chars, not "claude".
pub fn validate_agent(raw: Option<&str>) -> Option<&str> {
    let raw = raw?;
    let ok = !raw.is_empty()
        && raw.len() <= 24
        && raw != "claude"
        && raw.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then_some(raw)
}

const FALLBACK_COLORS: [&str; 4] = ["#22C55E", "#EAB308", "#60A5FA", "#E879F9"];

pub fn agent_color(id: &str) -> &'static str {
    if let Some((_, _, c)) = KNOWN_AGENTS.iter().find(|(t, _, _)| *t == id) {
        return c;
    }
    let mut h: i32 = 0;
    for c in id.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(c as i32);
    }
    FALLBACK_COLORS[(h.unsigned_abs() as usize) % FALLBACK_COLORS.len()]
}

pub fn agent_name(id: &str) -> String {
    KNOWN_AGENTS.iter().find(|(t, _, _)| *t == id).map_or_else(|| id.to_string(), |(_, n, _)| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_tags_are_validated_like_the_relay() {
        assert_eq!(validate_agent(Some("gemini")), Some("gemini"));
        assert_eq!(validate_agent(Some("claude")), None);
        assert_eq!(validate_agent(Some("Bad")), None);
        assert_eq!(validate_agent(Some(&"x".repeat(25))), None);
        assert_eq!(validate_agent(None), None);
    }

    #[test]
    fn only_approval_agents_get_a_card() {
        assert!(takes_card(None, None));
        assert!(takes_card(Some("codex"), None));
        assert!(!takes_card(Some("gemini"), None));
        assert!(takes_card(Some("antigravity"), Some(AGY_CARD_KIND)));
        assert!(!takes_card(Some("antigravity"), None));
    }

    #[test]
    fn declared_pills_are_sanitised_and_capped() {
        let (main, d) = sanitize("nope", &["integration_github".into(), "integration_github".into(), "integration_claude".into(), "x".into()]);
        assert_eq!(main, DEFAULT_MAIN_PILL);
        assert_eq!(d, vec!["integration_github".to_string()]);
        let five = ["integration_n8n", "integration_vercel", "integration_github", "integration_resend", "integration_notion"].map(String::from);
        assert_eq!(sanitize(DEFAULT_MAIN_PILL, &five).1, five[..MAX_DECLARED]);
    }

    #[test]
    fn unknown_agents_get_a_stable_colour() {
        assert_eq!(agent_color("codex"), "#2DD4BF");
        assert_eq!(agent_color("my-tool"), agent_color("my-tool"));
        assert_eq!(agent_name("my-tool"), "my-tool");
    }
}
