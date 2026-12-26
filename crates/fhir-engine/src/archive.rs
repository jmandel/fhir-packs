//! A pinned snapshot is evidence for one composition, never a live tag source.
//! The frozen resolver handles CI, exact releases and ambiguity. Archive policy
//! additionally disallows all relative root selectors and non-public channels.
use pack_compose::{ComposeRequest, ComposeStep, ComposerSession};
use pack_trust::RegistrySnapshot;
use std::error::Error;

pub(crate) fn begin(
    snapshot: RegistrySnapshot,
    digest: String,
    engine: String,
    request: ComposeRequest,
) -> Result<(ComposerSession, ComposeStep), Box<dyn Error>> {
    if request.allow_ci {
        return Err("archival replay forbids allowCI".into());
    }
    for root in &request.roots {
        let (id, version) = root
            .split_once('#')
            .ok_or("expected exact archival id#version")?;
        if id.is_empty()
            || version.is_empty()
            || version.contains('#')
            || version.eq_ignore_ascii_case("latest")
            || version.eq_ignore_ascii_case("current")
            || version
                .split('.')
                .any(|s| s.eq_ignore_ascii_case("x") || s == "*")
            || root.chars().any(char::is_whitespace)
        {
            return Err(format!("archival replay requires an exact published root: {root}").into());
        }
    }
    // Compare against the composer's actual dependency closure, including alias
    // mapping and patch selection. Never filter the snapshot and silently resolve
    // a different version. Unrelated CI rows must remain harmless.
    let blocked: Vec<_> = snapshot
        .versions
        .iter()
        .filter(|v| !matches!(v.channel.as_str(), "stable" | "published"))
        .filter_map(|v| v.desc_sha.clone())
        .collect();
    let (session, step) = ComposerSession::begin(snapshot, digest, engine, request)?;
    if let ComposeStep::NeedDescriptors(ref ids) = step
        && blocked.iter().any(|sha| ids.contains(sha))
    {
        return Err("archival replay requires published roots and dependencies".into());
    }
    Ok((session, step))
}
