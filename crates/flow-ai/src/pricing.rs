//! Rough list prices, to estimate what model calls cost. The same table as
//! `ui/src/lib/pricing.ts`, which shows a run's cost; agents use this one
//! to stop at their cost limit. Estimates only: providers change prices
//! and OpenRouter adds its margin.

/// USD per million input and output tokens for `model`, or `None` when its
/// price isn't known.
pub fn price_per_million(model: &str) -> Option<(f64, f64)> {
    let m = model.trim().to_ascii_lowercase();
    let has = |s: &str| m.contains(s);
    // Bare local model ids (Ollama's `llama3.2`, `qwen2.5:7b`) are free.
    let local = ["llama", "qwen", "mistral", "phi", "gemma", "deepseek-r1"]
        .iter()
        .any(|p| m.starts_with(p))
        && !m.contains('/');
    let price = if has("opus") {
        (15.0, 75.0)
    } else if has("sonnet") {
        (3.0, 15.0)
    } else if has("haiku") {
        (1.0, 5.0)
    } else if gpt5_variant(&m, "mini") || has("gpt-4o-mini") || has("gpt-4.1-mini") {
        (0.25, 2.0)
    } else if gpt5_variant(&m, "nano") || has("gpt-4.1-nano") {
        (0.05, 0.4)
    } else if has("gpt-5") || is_o3(&m) {
        (1.25, 10.0)
    } else if has("gpt-4o") || has("gpt-4.1") {
        (2.5, 10.0)
    } else if has("gemini") && has("flash") {
        (0.3, 2.5)
    } else if has("gemini") {
        (1.25, 10.0)
    } else if local {
        (0.0, 0.0)
    } else {
        return None;
    };
    Some(price)
}

/// `gpt-5-<variant>` or `gpt-5.<n>-<variant>`.
fn gpt5_variant(m: &str, variant: &str) -> bool {
    m.match_indices("gpt-5").any(|(i, _)| {
        let rest = &m[i + 5..];
        let rest = rest
            .strip_prefix('.')
            .map(|r| r.trim_start_matches(|c: char| c.is_ascii_digit()))
            .unwrap_or(rest);
        rest.strip_prefix('-')
            .is_some_and(|r| r.starts_with(variant))
    })
}

/// `o3` as a whole word.
fn is_o3(m: &str) -> bool {
    m.match_indices("o3").any(|(i, _)| {
        m[i + 2..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
    })
}

/// Estimated USD cost of a call to `model`, or `None` when its price
/// isn't known.
pub fn estimate_cost(model: &str, input_tokens: u64, output_tokens: u64) -> Option<f64> {
    let (input, output) = price_per_million(model)?;
    Some((input_tokens as f64 * input + output_tokens as f64 * output) / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_follow_the_ui_table() {
        assert_eq!(price_per_million("claude-sonnet-5-5"), Some((3.0, 15.0)));
        assert_eq!(
            price_per_million("anthropic/claude-opus-5-5"),
            Some((15.0, 75.0))
        );
        assert_eq!(price_per_million("gpt-5-mini"), Some((0.25, 2.0)));
        assert_eq!(price_per_million("gpt-5.2-nano"), Some((0.05, 0.4)));
        assert_eq!(price_per_million("gpt-5"), Some((1.25, 10.0)));
        assert_eq!(price_per_million("o3"), Some((1.25, 10.0)));
        assert_eq!(price_per_million("qwen2.5:7b"), Some((0.0, 0.0)));
        assert_eq!(price_per_million("mystery-model"), None);
        let cost = estimate_cost("claude-sonnet-5-5", 1_000_000, 100_000).unwrap();
        assert!((cost - 4.5).abs() < 1e-9);
    }
}
