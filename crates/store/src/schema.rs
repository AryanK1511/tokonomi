diesel::table! {
    usage_events (machine_id, event_id) {
        machine_id -> Text,
        event_id -> Text,
        tool -> Text,
        model -> Text,
        session_id -> Text,
        is_subagent -> Bool,
        subagent_id -> Nullable<Text>,
        project -> Nullable<Text>,
        parent_session_id -> Nullable<Text>,
        timestamp_us -> BigInt,
        day_utc -> Text,
        input_tokens -> BigInt,
        output_tokens -> BigInt,
        thinking_tokens -> BigInt,
        cache_read_tokens -> BigInt,
        cache_write_5m_tokens -> BigInt,
        cache_write_1h_tokens -> BigInt,
        synced_at -> Nullable<BigInt>,
        provider -> Nullable<Text>,
        response_hash -> Nullable<Text>,
        actual_spend_nanodollars -> Nullable<Text>,
        billing_observed_us -> Nullable<Text>,
    }
}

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
        secret_hash -> Nullable<Binary>,
        is_local -> Bool,
        created_at_us -> BigInt,
        revoked_at_us -> Nullable<BigInt>,
        os -> Nullable<Text>,
        arch -> Nullable<Text>,
        agent_version -> Nullable<Text>,
        last_seen_at_us -> Nullable<BigInt>,
    }
}

diesel::table! {
    sessions (machine_id, tool, session_id) {
        machine_id -> Text,
        tool -> Text,
        session_id -> Text,
        project -> Nullable<Text>,
        parent_session_id -> Nullable<Text>,
        is_subagent -> Bool,
        first_event_us -> BigInt,
        last_event_us -> BigInt,
        event_count -> BigInt,
        input_tokens -> BigInt,
        output_tokens -> BigInt,
        thinking_tokens -> BigInt,
        cache_read_tokens -> BigInt,
        cache_write_5m_tokens -> BigInt,
        cache_write_1h_tokens -> BigInt,
    }
}

diesel::table! {
    trace_chunks (machine_id, tool, source_hash, seq) {
        machine_id -> Text,
        tool -> Text,
        session_id -> Text,
        source_hash -> Text,
        seq -> BigInt,
        sha256 -> Text,
        blob_key -> Text,
        compressed_bytes -> BigInt,
        parser_version -> BigInt,
        captured_at_us -> BigInt,
        project -> Nullable<Text>,
        synced_at_us -> Nullable<BigInt>,
        indexed_at_us -> Nullable<BigInt>,
    }
}

diesel::table! {
    source_cursors (source_path) {
        source_path -> Text,
        file_id -> Nullable<Text>,
        byte_offset -> BigInt,
        last_row_idx -> Nullable<BigInt>,
        checkpoint_json -> Nullable<Text>,
    }
}

diesel::table! {
    trace_cursors (source_path) {
        source_path -> Text,
        file_id -> Nullable<Text>,
        byte_offset -> BigInt,
        last_row_idx -> Nullable<BigInt>,
        last_meta_idx -> Nullable<BigInt>,
        next_seq -> BigInt,
        source_hash -> Text,
    }
}

diesel::table! {
    integration_inventory (machine_id, integration_id) {
        machine_id -> Text,
        integration_id -> Text,
        metadata -> Text,
        advertised -> Bool,
    }
}

diesel::joinable!(integration_inventory -> machines (machine_id));
diesel::joinable!(usage_events -> machines (machine_id));
diesel::joinable!(join_tokens -> machines (machine_id));
diesel::joinable!(sessions -> machines (machine_id));
diesel::joinable!(trace_chunks -> machines (machine_id));

diesel::allow_tables_to_appear_in_same_query!(
    integration_inventory,
    join_tokens,
    machines,
    sessions,
    trace_chunks,
    usage_events,
);

diesel::table! {
    hub_owner (singleton) {
        singleton -> Integer,
        user_id -> Text,
        name -> Text,
        email -> Text,
        password_hash -> Text,
    }
}

diesel::table! {
    setup_code (singleton) {
        singleton -> Integer,
        digest -> Binary,
        expires_at_us -> BigInt,
    }
}

diesel::table! {
    browser_sessions (id) {
        id -> Text,
        user_id -> Text,
        digest -> Binary,
        browser -> Text,
        os -> Text,
        last_active_at_us -> BigInt,
        expires_at_us -> BigInt,
    }
}

diesel::table! {
    query_tokens (token_id) {
        token_id -> Text,
        label -> Text,
        scope -> Text,
        token_hash -> Binary,
        created_at_us -> BigInt,
        last_used_at_us -> Nullable<BigInt>,
        revoked_at_us -> Nullable<BigInt>,
    }
}
