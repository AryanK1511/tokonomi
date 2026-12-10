// @generated automatically by Diesel CLI.

diesel::table! {
    join_tokens (token_hash) {
        token_hash -> Binary,
        machine_id -> Nullable<Text>,
        created_at_us -> BigInt,
        expires_at_us -> BigInt,
        consumed_at_us -> Nullable<BigInt>,
    }
}

diesel::table! {
    machines (machine_id) {
        machine_id -> Text,
        hostname -> Text,
        secret_hash -> Binary,
        created_at_us -> BigInt,
        revoked_at_us -> Nullable<BigInt>,
    }
}

diesel::table! {
    usage_events (machine_id, event_id) {
        machine_id -> Text,
        event_id -> Text,
        tool -> Text,
        event_json -> Text,
    }
}

diesel::joinable!(join_tokens -> machines (machine_id));
diesel::joinable!(usage_events -> machines (machine_id));

diesel::allow_tables_to_appear_in_same_query!(join_tokens, machines, usage_events,);
