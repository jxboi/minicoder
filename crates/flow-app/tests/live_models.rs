//! Opt-in behavior checks against OpenRouter. Normal workspace tests skip these.

mod common;
#[path = "common/github.rs"]
mod github;
#[path = "common/live_models/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flow_ai::{
    AiError, AiSettings, ChatRequest, ChatResponse, Endpoints, KeyStore, Keychain, OnDelta, Output,
    Provider, ProviderKind,
};
use support::{Case, Fixture, Label, NODE_BUDGET, Reply};
use tokio::sync::Mutex as AsyncMutex;

const DEFAULT_BUDGET: f64 = 0.25;
const MIN_AGREEMENT: f64 = 0.75;

#[derive(Default)]
struct Ledger {
    spent: f64,
    unaccounted: bool,
}

struct Metered {
    inner: flow_ai::OpenAi,
    rates: (f64, f64),
    budget: f64,
    ledger: Arc<AsyncMutex<Ledger>>,
    replies: Mutex<Vec<Reply>>,
}

#[async_trait::async_trait]
impl Provider for Metered {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Openrouter
    }

    async fn chat(
        &self,
        req: &ChatRequest,
        on_delta: OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        let schema_bytes = match &req.output {
            Output::Json(schema) => schema.to_string().len(),
            Output::Text => 0,
        };
        // These prompts are text only. Allow one token per byte plus
        // overhead for the provider's schema and message framing.
        let input = req.system.as_ref().map_or(0, String::len)
            + req
                .messages
                .iter()
                .map(|m| m.text().len() + 16)
                .sum::<usize>()
            + schema_bytes * 2
            + 256;
        let worst = (input as f64 * self.rates.0 + f64::from(req.max_tokens) * self.rates.1) / 1e6;
        let mut ledger = self.ledger.lock().await;
        if ledger.unaccounted {
            return Err(AiError::Protocol(
                "live budget paused after a request without billing data".into(),
            ));
        }
        let case_spent: f64 = self
            .replies
            .lock()
            .unwrap()
            .iter()
            .fold(0.0, |spent, r| spent + r.cost);
        let left = (self.budget - ledger.spent).min(NODE_BUDGET - case_spent);
        if left <= 0.0 || worst > left {
            return Err(AiError::Protocol(format!(
                "live budget stopped a request estimated at ${worst:.6} with ${left:.6} left"
            )));
        }

        // Set this before sending. If the request fails or is cancelled,
        // the suite stops spending until billing can be accounted for.
        ledger.unaccounted = true;
        let response = self.inner.chat(req, on_delta).await.map_err(|e| {
            // The upstream error body is arbitrary and can echo credentials.
            let detail = match e {
                AiError::Http { status, .. } => format!("HTTP {status}"),
                AiError::Network { .. } => "network error".into(),
                _ => "invalid response".into(),
            };
            AiError::Protocol(format!("OpenRouter request failed ({detail})"))
        })?;
        let cost = response
            .cost
            .ok_or_else(|| AiError::Protocol("OpenRouter did not return usage.cost".into()))?;
        ledger.spent += cost;
        ledger.unaccounted = false;
        self.replies.lock().unwrap().push(Reply {
            prompt_sha256: support::prompt_hash(req),
            text: response.text(),
            input_tokens: response.usage.input_tokens,
            output_tokens: response.usage.output_tokens,
            cost,
        });
        if cost > left {
            return Err(AiError::Protocol(format!(
                "OpenRouter billed ${cost:.9} with ${left:.9} left"
            )));
        }
        Ok(response)
    }
}

#[tokio::test]
#[ignore = "uses a real OpenRouter key and may incur charges"]
async fn issue_nodes_against_openrouter() {
    let path = common::repo().join("target/live-report.md");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut report = String::from(
        "# Live model checks\n\n| Case | Result | Model | Input tokens | Output tokens | Billed USD |\n| --- | --- | --- | ---: | ---: | ---: |\n",
    );
    let mut totals = flow_ai::Usage::default();
    let ledger = Arc::new(AsyncMutex::new(Ledger::default()));
    let result = run_checks(&mut report, &mut totals, &ledger).await;
    let ledger = ledger.lock().await;
    if let Err(why) = &result {
        writeln!(report, "\n{why}").unwrap();
    }
    if ledger.unaccounted {
        report.push_str("\nOpenRouter billing data was unavailable for one request. The totals include the usage received.\n");
    }
    let total = format!(
        "Total: {} input tokens, {} output tokens, ${:.9} billed by OpenRouter{}",
        totals.input_tokens,
        totals.output_tokens,
        ledger.spent,
        if ledger.unaccounted { " (partial)" } else { "" }
    );
    writeln!(report, "\n{total}").unwrap();
    fs::write(path, report).unwrap();
    if let Err(why) = &result {
        eprintln!("{why}");
    }
    println!("{total}");
    assert!(
        result.is_ok(),
        "live model checks failed; see target/live-report.md"
    );
}

async fn run_checks(
    report: &mut String,
    totals: &mut flow_ai::Usage,
    ledger: &Arc<AsyncMutex<Ledger>>,
) -> Result<(), String> {
    let Some(key) = openrouter_key()? else {
        println!("skipped: no OpenRouter key");
        for case in Case::ALL {
            writeln!(
                report,
                "| {} | skipped: no OpenRouter key | — | 0 | 0 | 0 |",
                case.id()
            )
            .unwrap();
        }
        return Ok(());
    };
    let model = env_value("LIVE_MODEL")?.unwrap_or_else(|| AiSettings::default().openrouter_model);
    if !model
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_./:@".contains(&b))
    {
        return Err("LIVE_MODEL must be an OpenRouter model ID".into());
    }
    let budget = env_value("LIVE_BUDGET")?
        .map(|value| {
            value
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.0)
        })
        .unwrap_or(Some(DEFAULT_BUDGET))
        .ok_or("LIVE_BUDGET must be a finite, non-negative USD amount")?;
    let rates = flow_ai::pricing::price_per_million(&model)
        .filter(|_| model.contains('/'))
        .ok_or(
            "LIVE_MODEL must name an OpenRouter model with known rates in the app's pricing table",
        )?;
    let endpoint = Endpoints::default().openrouter;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "couldn't initialize the OpenRouter HTTP client")?;
    let record = std::env::var_os("LIVE_RECORD").is_some_and(|value| value == "1");
    let mut failures = Vec::new();
    let mut agreement = Vec::new();
    let mut fixtures = Vec::new();
    // Exercise ordinary manual workflows through the same provider and billing ledger.
    use serde_json::json;
    let labels = json!({"labels": ["Billing", "Technical", "Other"]});
    let schema = json!({"type":"object","properties":{"code":{"type":"string"},"quantity":{"type":"integer"},"city":{"type":"string"}}});
    let cases = [
        (
            "Billing",
            "ai.classify",
            labels.clone(),
            "My credit card was charged twice for the same order. Please refund the duplicate.",
        ),
        (
            "Technical",
            "ai.classify",
            labels,
            "The mobile app crashes every time I upload a photo.",
        ),
        (
            "Shipment",
            "ai.extract",
            json!({"schema":schema.to_string()}),
            "Send 17 chairs to Kyoto on order MC-874.",
        ),
        (
            "Brief",
            "ai.summarize",
            json!({"length":"short"}),
            "The workshop was moved to Friday at 14:00. The venue is Room 7. Maya is responsible for the projector. Please inform all registered guests of the change.",
        ),
        (
            "Translate",
            "ai.prompt",
            json!({"prompt":"Translate this notice into Spanish. Keep the booking reference and time unchanged. Return just the translated notice: {{ input.text }}","maxTokens":100,"temperature":0}),
            "Your booking MC-901 is confirmed for 15:30.",
        ),
    ];
    for (name, kind, mut config, text) in cases {
        let meter = Arc::new(Metered {
            inner: flow_ai::OpenAi::openrouter(http.clone(), &endpoint, &key)
                .with_price_ceiling(rates.0, rates.1),
            rates,
            budget,
            ledger: ledger.clone(),
            replies: Mutex::default(),
        });
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let app = common::services_with_ai(
            &dir.path().join("test.db"),
            Arc::new(common::Host::default()),
            "http://127.0.0.1:1",
            Arc::new(flow_ai::Ai::with_provider(meter.clone())),
        );
        let mut workflow = common::example("shout.json");
        workflow.name = name.to_owned();
        let node = workflow.nodes.iter_mut().find(|n| n.id == "upper").unwrap();
        node.kind = kind.into();
        node.label = Some(name.into());
        config["provider"] = json!("openrouter");
        config["model"] = json!(model);
        node.config = config;
        let request = flow_runtime::RunRequest::new(workflow, json!({"text":text}));
        let run = app
            .runtime
            .start(request, Arc::new(|_| {}))
            .map_err(|e| e.to_string())?
            .wait()
            .await
            .ok_or("no run")?;
        let replies = std::mem::take(&mut *meter.replies.lock().unwrap());
        let input: u64 = replies.iter().map(|r| r.input_tokens).sum();
        let output: u64 = replies.iter().map(|r| r.output_tokens).sum();
        let cost: f64 = replies.iter().map(|r| r.cost).sum();
        totals.input_tokens += input;
        totals.output_tokens += output;
        let value = run
            .nodes
            .get("show")
            .and_then(|n| n.outputs.as_ref())
            .and_then(|p| p.get("display"))
            .map(|v| v["value"].clone())
            .unwrap_or_default();
        let answer = value.as_str().unwrap_or_default().to_lowercase();
        let valid = match name {
            "Shipment" => value == json!({"code":"MC-874","quantity":17,"city":"Kyoto"}),
            "Brief" => {
                let day = answer.contains("friday");
                let room = answer.contains("7");
                let owner = answer.contains("maya");
                let time = ["14:00", "2 pm", "2:00 pm", "2 p.m.", "2:00 p.m."]
                    .iter()
                    .any(|s| answer.contains(s));
                println!("Brief details day={day} time={time} room={room} owner={owner}");
                println!(
                    "Synthetic brief {:?}",
                    answer.chars().take(400).collect::<String>()
                );
                day && room && owner && time
            }
            "Translate" => ["mc-901", "15:30", "reserva", "confirmad"]
                .iter()
                .all(|s| answer.contains(s)),
            _ => value == name,
        };
        let usage_ok = run
            .nodes
            .get("upper")
            .and_then(|n| n.usage.as_ref())
            .is_some_and(|u| {
                u.input_tokens == input
                    && u.output_tokens == output
                    && u.model == model
                    && u.calls == 1
                    && input > 0
                    && output > 0
            });
        let passed = valid && usage_ok && run.status == flow_core::run::RunStatus::Succeeded;
        let status = if passed { "passed" } else { "failed" };
        println!(
            "{name} {status} input={input} output={output} cost={cost:.9} valid={valid} usage_ok={usage_ok}"
        );
        writeln!(
            report,
            "| {name} | {status} | {model} | {input} | {output} | ${cost:.9} |"
        )
        .unwrap();
        if !passed {
            failures.push(format!("{name} failed, valid={valid}, usage_ok={usage_ok}"));
        }
    }
    for case in Case::ALL {
        let meter = Arc::new(Metered {
            inner: flow_ai::OpenAi::openrouter(http.clone(), &endpoint, &key)
                .with_price_ceiling(rates.0, rates.1),
            rates,
            budget,
            ledger: ledger.clone(),
            replies: Mutex::default(),
        });
        let outcome = support::run(case, &model, meter.clone()).await;
        let replies = std::mem::take(&mut *meter.replies.lock().unwrap());
        let result = outcome.and_then(|out| {
            support::check_accounting(&model, &out, &replies)?;
            support::check_reply(case, replies.last().ok_or("no model reply")?)?;
            agreement.extend(out.agreement);
            Ok(())
        });
        let usage = flow_ai::Usage {
            input_tokens: replies.iter().map(|r| r.input_tokens).sum(),
            output_tokens: replies.iter().map(|r| r.output_tokens).sum(),
        };
        totals.input_tokens += usage.input_tokens;
        totals.output_tokens += usage.output_tokens;
        let cost: f64 = replies.iter().fold(0.0, |spent, r| spent + r.cost);
        let status = if result.is_ok() { "passed" } else { "failed" };
        writeln!(
            report,
            "| {} | {status} | {model} | {} | {} | ${cost:.9} |",
            case.id(),
            usage.input_tokens,
            usage.output_tokens
        )
        .unwrap();
        match result {
            Ok(()) if record => fixtures.push((
                case,
                Fixture {
                    model: model.clone(),
                    replies,
                },
            )),
            Ok(()) => {}
            Err(why) => failures.push(format!("{}: {why}", case.id())),
        }
    }
    if !agreement.is_empty() {
        report_agreement(report, &agreement);
    }
    if !failures.is_empty() {
        return Err(failures.join("\n\n"));
    }
    for (case, fixture) in fixtures {
        let path = case.fixture();
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut file, &fixture).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut file, b"\n").map_err(|e| e.to_string())?;
        file.persist(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn report_agreement(report: &mut String, agreement: &[(Label, bool)]) {
    report.push_str("\n## Maintainer label agreement\n\n| Expected | Agreed | Issues | Agreement |\n| --- | ---: | ---: | ---: |\n");
    let mut scores = BTreeMap::<Label, (usize, usize)>::new();
    for &(label, agrees) in agreement {
        let (matched, count) = scores.entry(label).or_default();
        *matched += usize::from(agrees);
        *count += 1;
    }
    for (label, (matched, count)) in scores {
        let percent = 100.0 * matched as f64 / count as f64;
        writeln!(
            report,
            "| {} | {matched} | {count} | {percent:.0}% |",
            label.name()
        )
        .unwrap();
    }
    let matched = agreement.iter().filter(|(_, agrees)| *agrees).count();
    let count = agreement.len();
    let fraction = matched as f64 / count as f64;
    let percent = fraction * 100.0;
    writeln!(
        report,
        "| **Overall** | {matched} | {count} | **{percent:.0}%** |"
    )
    .unwrap();
    if fraction < MIN_AGREEMENT {
        let message = format!("Label agreement was {percent:.0}%, below 75%.");
        writeln!(report, "\n> **Warning:** {message}").unwrap();
        println!("::warning::{message}");
    }
}

fn env_value(name: &str) -> Result<Option<String>, String> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value.trim().to_string()).filter(|v| !v.is_empty())),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("{name} must be UTF-8")),
    }
}

fn openrouter_key() -> Result<Option<String>, String> {
    if std::env::var_os("OPENROUTER_API_KEY").is_some() || std::env::var_os("CI").is_some() {
        return env_value("OPENROUTER_API_KEY");
    }
    Keychain::new(flow_app::APP_ID)
        .get(ProviderKind::Openrouter)
        .map(|key| key.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        .map_err(|_| "couldn't read the OpenRouter key from the app's keychain".into())
}
