// @generated automatically by Diesel CLI.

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
    usage_events (event_id) {
        event_id -> Text,
        tool -> Text,
        model -> Text,
        session_id -> Text,
        is_subagent -> Bool,
        subagent_id -> Nullable<Text>,
        timestamp_us -> BigInt,
        day_utc -> Text,
        input_tokens -> BigInt,
        output_tokens -> BigInt,
        thinking_tokens -> BigInt,
        cache_read_tokens -> BigInt,
        cache_write_5m_tokens -> BigInt,
        cache_write_1h_tokens -> BigInt,
        synced_at -> Nullable<BigInt>,
        project -> Nullable<Text>,
        parent_session_id -> Nullable<Text>,
    }
}

diesel::allow_tables_to_appear_in_same_query!(source_cursors, trace_cursors, usage_events,);
