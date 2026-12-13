use crate::model::{Tool, hash_fields};

pub const BACKFILL_BYTES_PER_SEC: u64 = 1_048_576;

pub fn compute_source_hash(
    tool: Tool,
    source_path: &str,
    file_id: Option<&str>,
    generation_us: i64,
) -> String {
    hash_fields(&[
        tool.as_str(),
        source_path,
        file_id.unwrap_or(""),
        &generation_us.to_string(),
    ])
}

pub fn blob_key(machine_id: &str, tool: Tool, source_hash: &str, seq: u64) -> String {
    format!(
        "traces/{machine_id}/{}/{source_hash}/{seq:08}.zst",
        tool.as_str()
    )
}

pub fn throttle_delay_us(compressed_bytes_sent: u64, elapsed_us: u64, backfill: bool) -> u64 {
    if !backfill {
        return 0;
    }
    let needed = (u128::from(compressed_bytes_sent) * 1_000_000)
        .div_ceil(u128::from(BACKFILL_BYTES_PER_SEC));
    u64::try_from(needed.saturating_sub(u128::from(elapsed_us))).unwrap_or(u64::MAX)
}
