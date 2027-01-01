use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tipple_provider::TokenUsage;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestUsage {
    pub turn: usize,
    pub request: usize,
    pub provider: String,
    pub model: String,
    pub usage: TokenUsage,
    pub cost_usd: Option<f64>,
    pub total_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TurnUsage {
    pub turn: usize,
    pub requests: usize,
    pub usage: TokenUsage,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TurnLedgerSummary {
    pub turns: usize,
    pub requests: usize,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_creation_input_tokens: u32,
    pub cache_read_input_tokens: u32,
    pub cost_usd: Option<f64>,
}

impl TurnLedgerSummary {
    pub fn total_tokens(&self) -> u32 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_creation_input_tokens)
            .saturating_add(self.cache_read_input_tokens)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TurnLedger {
    turns: BTreeMap<usize, TurnUsage>,
    requests: Vec<RequestUsage>,
}

impl TurnLedger {
    pub fn record(&mut self, request: RequestUsage) {
        let entry = self.turns.entry(request.turn).or_insert_with(|| TurnUsage {
            turn: request.turn,
            ..TurnUsage::default()
        });
        entry.requests += 1;
        entry.usage.input_tokens += request.usage.input_tokens;
        entry.usage.output_tokens += request.usage.output_tokens;
        entry.usage.cache_creation_input_tokens += request.usage.cache_creation_input_tokens;
        entry.usage.cache_read_input_tokens += request.usage.cache_read_input_tokens;
        if let Some(cost) = request.cost_usd {
            entry.cost_usd = Some(entry.cost_usd.unwrap_or(0.0) + cost);
        }
        self.requests.push(request);
    }

    pub fn is_empty(&self) -> bool {
        self.requests.is_empty()
    }

    pub fn requests(&self) -> &[RequestUsage] {
        &self.requests
    }

    pub fn turn_entries(&self) -> Vec<TurnUsage> {
        self.turns.values().cloned().collect()
    }

    pub fn request_count(&self) -> usize {
        self.requests.len()
    }

    pub fn turn_count(&self) -> usize {
        self.turns.len()
    }

    pub fn usage(&self) -> TokenUsage {
        let mut usage = TokenUsage::default();
        for entry in self.turns.values() {
            usage.input_tokens += entry.usage.input_tokens;
            usage.output_tokens += entry.usage.output_tokens;
            usage.cache_creation_input_tokens += entry.usage.cache_creation_input_tokens;
            usage.cache_read_input_tokens += entry.usage.cache_read_input_tokens;
        }
        usage
    }

    pub fn cost_usd(&self) -> Option<f64> {
        let mut total = 0.0;
        let mut has_cost = false;
        for entry in self.turns.values() {
            if let Some(cost) = entry.cost_usd {
                total += cost;
                has_cost = true;
            }
        }
        if has_cost {
            Some(total)
        } else {
            None
        }
    }

    pub fn summary(&self) -> TurnLedgerSummary {
        let usage = self.usage();
        TurnLedgerSummary {
            turns: self.turn_count(),
            requests: self.request_count(),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_creation_input_tokens: usage.cache_creation_input_tokens,
            cache_read_input_tokens: usage.cache_read_input_tokens,
            cost_usd: self.cost_usd(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(
        turn: usize,
        request: usize,
        input: u32,
        output: u32,
        cost: Option<f64>,
    ) -> RequestUsage {
        RequestUsage {
            turn,
            request,
            provider: "anthropic".to_string(),
            model: "claude".to_string(),
            usage: TokenUsage {
                input_tokens: input,
                output_tokens: output,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
            },
            cost_usd: cost,
            total_cost_usd: cost,
        }
    }

    #[test]
    fn groups_requests_per_turn_and_sums_totals() {
        let mut ledger = TurnLedger::default();
        assert!(ledger.is_empty());
        assert_eq!(ledger.cost_usd(), None);
        ledger.record(request(1, 1, 100, 20, Some(0.001)));
        ledger.record(request(1, 2, 50, 10, Some(0.0005)));
        ledger.record(request(2, 1, 200, 40, Some(0.002)));
        assert!(!ledger.is_empty());
        assert_eq!(ledger.request_count(), 3);
        assert_eq!(ledger.turn_count(), 2);
        assert_eq!(ledger.requests()[1].request, 2);
        let entries = ledger.turn_entries();
        assert_eq!(entries[0].turn, 1);
        assert_eq!(entries[0].requests, 2);
        assert_eq!(entries[0].usage.input_tokens, 150);
        assert_eq!(entries[0].usage.output_tokens, 30);
        assert!((entries[0].cost_usd.unwrap() - 0.0015).abs() < 1e-12);
        let summary = ledger.summary();
        assert_eq!(summary.turns, 2);
        assert_eq!(summary.requests, 3);
        assert_eq!(summary.input_tokens, 350);
        assert_eq!(summary.output_tokens, 70);
        assert_eq!(summary.total_tokens(), 420);
        assert!((summary.cost_usd.unwrap() - 0.0035).abs() < 1e-12);
    }

    #[test]
    fn unpriced_requests_report_no_cost() {
        let mut ledger = TurnLedger::default();
        ledger.record(request(1, 1, 10, 5, None));
        assert_eq!(ledger.cost_usd(), None);
        assert_eq!(ledger.summary().cost_usd, None);
        assert_eq!(ledger.summary().turns, 1);
    }
}
