use crate::{StoreError, TokonomiStore};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Text},
};
use tokonomi_core::pricing::{Observation, PriceCatalog, PriceHistory};

#[derive(QueryableByName)]
struct Record {
    #[diesel(sql_type=Text)]
    model: String,
    #[diesel(sql_type=Text)]
    card: String,
}

impl TokonomiStore {
    pub fn observe_catalog(&self, catalog: &PriceCatalog) -> Result<PriceHistory, StoreError> {
        self.conn()?.immediate_transaction(|conn| {
            let mut history = PriceHistory::new();
            for row in
                diesel::sql_query("SELECT model,card FROM rate_history ORDER BY model, observed")
                    .load::<Record>(conn)?
            {
                let observation: Observation = serde_json::from_str(&row.card)?;
                history.entry(row.model).or_default().push(observation);
            }
            for (model, card) in &catalog.models {
                if model.starts_with("litellm:") || model.starts_with("models.dev:") {
                    continue;
                }
                let current = catalog.observation(model, card);
                let entries = history.entry(model.clone()).or_default();
                if entries.last().is_some_and(|prev| {
                    prev.observed_at_us >= current.observed_at_us
                        || (prev.card == current.card && prev.source == current.source)
                }) {
                    continue;
                }
                diesel::sql_query("INSERT INTO rate_history(model,observed,card) VALUES (?,?,?)")
                    .bind::<Text, _>(model)
                    .bind::<BigInt, _>(current.observed_at_us)
                    .bind::<Text, _>(serde_json::to_string(&current)?)
                    .execute(conn)?;
                entries.push(current);
            }
            Ok(history)
        })
    }
}
