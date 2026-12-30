use super::SchedulerError;
use crate::supervisor::AttemptReport;
use hinomo_core::domain::{OomBackoffDelta, OomBackoffPolicy, OomDecision, OomParameters};
use serde_json::{Map, Value};

/// Prepare the next invocation without modifying the stored plan or checkpoint
/// identity. Admission may already have increased the CPU swap count.
pub(super) fn after_oom(
    policy: OomBackoffPolicy,
    attempt: u32,
    params: &mut Map<String, Value>,
    report: &AttemptReport,
) -> Result<OomBackoffDelta, SchedulerError> {
    if let Some(profile) = report.seedvr2_offload {
        profile.apply(params);
    }
    let current: OomParameters = serde_json::from_value(Value::Object(params.clone()))
        .map_err(|_| SchedulerError::InvalidJob)?;
    let OomDecision::Retry(delta) = policy.after_oom(attempt, current) else {
        return Err(
            match (policy.swap_before_tiling, report.available_before_mb) {
                (true, Some(free_mb)) => SchedulerError::SeedOutOfMemory { free_mb },
                _ => SchedulerError::StageFailed,
            },
        );
    };
    let reduced = serde_json::to_value(&delta.after).map_err(|_| SchedulerError::InvalidJob)?;
    if let Value::Object(reduced) = reduced {
        params.extend(reduced.into_iter().filter(|(_, value)| !value.is_null()));
    }
    for (key, tile) in [
        ("tile_overlap", delta.after.tile_size),
        (
            "vae_overlap",
            [
                delta.after.vae_encode_tile_size,
                delta.after.vae_decode_tile_size,
            ]
            .into_iter()
            .flatten()
            .min(),
        ),
    ] {
        if let (Some(tile), Some(overlap)) = (tile, params.get(key).and_then(Value::as_u64)) {
            let limit = u64::from((tile / 2).saturating_sub(1));
            if overlap > limit {
                params.insert(key.into(), limit.into());
            }
        }
    }
    params.insert(
        "backoff".into(),
        serde_json::to_value(&delta).map_err(|_| SchedulerError::InvalidJob)?,
    );
    Ok(delta)
}
