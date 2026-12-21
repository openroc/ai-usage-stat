//! Cost estimation.
//!
//! Most agents report `cost = 0` because the user pays a flat subscription. The agents
//! that ship a price book (`~/.dsh/storages/dsh-context/price-book.v1.json` and
//! `%LOCALAPPDATA%\hermes\models_dev_cache.json`) know the list price per model, so the
//! cache stores only what the agent reported and the cost is worked out here.
//!
//! Prices in the book are per million tokens. A model whose price is all zeros is
//! included in a subscription plan and is reported as such rather than as free usage.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

impl Price {
    fn is_free(&self) -> bool {
        self.input == 0.0 && self.output == 0.0 && self.cache_read == 0.0 && self.cache_write == 0.0
    }
}

/// How a price was found, so the report can be honest about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriceMatch {
    /// The provider and the model both matched.
    Exact,
    /// The model matched, but under another provider.
    ModelOnly,
    /// The model matched through its canonical `provider/model` id.
    Canonical,
    /// The provider lists the model, but at zero cost: a subscription plan.
    Included,
    /// No price is known for this model.
    Unknown,
}

#[derive(Clone, Debug)]
pub struct PriceBook {
    /// `provider/model` and bare `model` keys.
    by_key: HashMap<String, Price>,
    /// `canonical_model_id` keys.
    by_canonical: HashMap<String, Price>,
    /// The canonical id of a model, so a model can be priced without its provider.
    canonical_of: HashMap<String, String>,
    /// Every provider that offers a model, used for the model-only fallback.
    sources: Vec<(String, String, Price)>,
}

impl Default for PriceBook {
    fn default() -> Self {
        PriceBook {
            by_key: HashMap::new(),
            by_canonical: HashMap::new(),
            canonical_of: HashMap::new(),
            sources: Vec::new(),
        }
    }
}

impl PriceBook {
    /// Loads every price book that exists, later books not overriding earlier ones.
    pub fn load(paths: &[std::path::PathBuf]) -> PriceBook {
        let mut book = PriceBook::default();
        for path in paths {
            book.load_file(path);
        }
        book
    }

    fn load_file(&mut self, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(root) = serde_json::from_str::<Value>(&text) else { return };

        // The harness book nests everything under `source`; the hermes cache does not.
        let providers = match root.get("source") {
            Some(source) => source.clone(),
            None => root,
        };
        let Some(providers) = providers.as_object() else { return };

        for (provider, entry) in providers {
            let Some(models) = entry.get("models").and_then(|m| m.as_object()) else { continue };
            for (model, spec) in models {
                let Some(cost) = spec.get("cost") else { continue };
                let price = Price {
                    input: cost.get("input").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    output: cost.get("output").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    cache_read: cost.get("cache_read").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    cache_write: cost.get("cache_write").and_then(|v| v.as_f64()).unwrap_or(0.0),
                };
                self.insert(provider, model, price);
                if let Some(canonical) = spec.get("canonical_model_id").and_then(|v| v.as_str()) {
                    self.by_canonical.entry(canonical.to_string()).or_insert(price);
                    self.canonical_of
                        .entry(model.to_string())
                        .or_insert_with(|| canonical.to_string());
                }
            }
        }
    }

    fn insert(&mut self, provider: &str, model: &str, price: Price) {
        let key = format!("{provider}/{model}");
        self.by_key.entry(key).or_insert(price);
        // The bare model name is only a fallback, so it should carry the list price of a
        // provider that actually charges, not a coding plan that includes the model.
        match self.by_key.get(model) {
            Some(existing) if existing.is_free() && !price.is_free() => {
                self.by_key.insert(model.to_string(), price);
            }
            None => {
                self.by_key.insert(model.to_string(), price);
            }
            _ => {}
        }
        self.sources.push((provider.to_string(), model.to_string(), price));
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    /// Finds the price for a provider/model pair.
    pub fn lookup(&self, provider: &str, model: &str) -> (Price, PriceMatch) {
        if model.is_empty() {
            return (Price::default(), PriceMatch::Unknown);
        }
        // A provider may be written as `custom_provider:oneapi` or carry a suffix.
        let providers: Vec<&str> = std::iter::once(provider)
            .chain(provider.rsplit(':').next())
            .filter(|p| !p.is_empty())
            .collect();

        for p in &providers {
            if let Some(price) = self.by_key.get(&format!("{p}/{model}")) {
                return (*price, self.match_kind(*price, PriceMatch::Exact));
            }
        }
        for p in &providers {
            if let Some(price) = self.by_canonical.get(&format!("{p}/{model}")) {
                return (*price, self.match_kind(*price, PriceMatch::Canonical));
            }
        }
        if let Some(price) = self.by_canonical.get(model) {
            return (*price, self.match_kind(*price, PriceMatch::Canonical));
        }
        // The model is known but the provider is not: price it as its canonical model.
        if let Some(canonical) = self.canonical_of.get(model) {
            if let Some(price) = self.by_key.get(canonical) {
                return (*price, self.match_kind(*price, PriceMatch::ModelOnly));
            }
        }
        if let Some(price) = self.by_key.get(model) {
            return (*price, self.match_kind(*price, PriceMatch::ModelOnly));
        }
        (Price::default(), PriceMatch::Unknown)
    }

    fn match_kind(&self, price: Price, kind: PriceMatch) -> PriceMatch {
        if price.is_free() {
            PriceMatch::Included
        } else {
            kind
        }
    }

    /// The cost of a record's tokens at the given price.
    pub fn cost(&self, price: Price, tokens: &TokenCounts) -> f64 {
        let per_million = |tokens: i64, price: f64| tokens as f64 / 1_000_000.0 * price;
        per_million(tokens.input, price.input)
            + per_million(tokens.output, price.output)
            + per_million(tokens.cache_read, price.cache_read)
            + per_million(tokens.cache_write, price.cache_write)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TokenCounts {
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn price(input: f64, output: f64) -> Price {
        Price {
            input,
            output,
            cache_read: input * 0.1,
            cache_write: input * 0.2,
        }
    }

    fn book() -> PriceBook {
        let mut book = PriceBook::default();
        book.insert("openai", "gpt-5", price(1.0, 2.0));
        book.insert("minimax", "MiniMax-M2.7", price(3.0, 6.0));
        book.insert("minimax-cn-coding-plan", "MiniMax-M2.7", Price::default());
        book
    }

    #[test]
    fn exact_provider_and_model_wins() {
        let book = book();
        let (price, kind) = book.lookup("openai", "gpt-5");
        assert_eq!(kind, PriceMatch::Exact);
        assert_eq!(price.input, 1.0);
    }

    #[test]
    fn a_zero_price_provider_is_a_plan() {
        let book = book();
        let (_, kind) = book.lookup("minimax-cn-coding-plan", "MiniMax-M2.7");
        assert_eq!(kind, PriceMatch::Included);
    }

    #[test]
    fn an_unknown_provider_falls_back_to_the_model() {
        let book = book();
        let (price, kind) = book.lookup("custom_provider:oneapi", "MiniMax-M2.7");
        assert_eq!(kind, PriceMatch::ModelOnly);
        // The bare model name must carry the price of a provider that charges.
        assert_eq!(price.input, 3.0);
    }

    #[test]
    fn an_unknown_model_is_unknown() {
        let book = book();
        let (_, kind) = book.lookup("openai", "no-such-model");
        assert_eq!(kind, PriceMatch::Unknown);
    }

    #[test]
    fn cost_is_per_million_tokens() {
        let book = book();
        let (price, _) = book.lookup("openai", "gpt-5");
        let cost = book.cost(
            price,
            &TokenCounts {
                input: 1_000_000,
                output: 2_000_000,
                cache_read: 0,
                cache_write: 0,
            },
        );
        assert!((cost - 5.0).abs() < 1e-9);
    }
}
