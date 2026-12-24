//! Read-only SQLite point-lookup latency benchmark for IG packs (especially giant VSAC ValueSets).

use rusqlite::{params, Connection, OpenFlags};
use serde::Serialize;
use std::path::Path;
use std::time::Instant;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GiantVsBench {
    pub vs_id: i64,
    pub name: String,
    pub url: String,
    pub member_count: i64,
    pub sample_system: String,
    pub sample_code: String,
    pub sample_display: Option<String>,
    pub hit_mean_us: f64,
    pub hit_p50_us: f64,
    pub hit_p95_us: f64,
    pub miss_mean_us: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackBenchReport {
    pub sqlite_path: String,
    pub sqlite_bytes: u64,
    pub open_ms: f64,
    pub total_value_sets: i64,
    pub total_vs_members: i64,
    pub total_code_systems: i64,
    pub total_cs_concepts: i64,
    pub largest_value_sets: Vec<GiantVsBench>,
}

pub fn run_pack_bench(sqlite_path: &Path, iters: usize) -> Result<PackBenchReport, String> {
    let sqlite_bytes = std::fs::metadata(sqlite_path)
        .map_err(|e| format!("stat {}: {e}", sqlite_path.display()))?
        .len();

    let t_open = Instant::now();
    let db = Connection::open_with_flags(
        sqlite_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open readonly {}: {e}", sqlite_path.display()))?;
    db.execute_batch("PRAGMA query_only = ON;")
        .map_err(|e| format!("query_only: {e}"))?;
    let open_ms = (t_open.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0;

    let total_value_sets: i64 = db
        .query_row("SELECT count(*) FROM tx_value_set", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let total_vs_members: i64 = db
        .query_row("SELECT count(*) FROM tx_vs_member", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let total_code_systems: i64 = db
        .query_row("SELECT count(*) FROM tx_code_system", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let total_cs_concepts: i64 = db
        .query_row("SELECT count(*) FROM tx_cs_concept", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;

    // Find top 10 largest ValueSets by member_count
    let mut top_vs: Vec<(i64, String, String, i64)> = Vec::new();
    {
        let mut stmt = db
            .prepare(
                "SELECT vs_id, COALESCE(name, id, url), url, member_count
                 FROM tx_value_set
                 WHERE member_count > 0
                 ORDER BY member_count DESC
                 LIMIT 10",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            top_vs.push((
                r.get(0).map_err(|e| e.to_string())?,
                r.get(1).map_err(|e| e.to_string())?,
                r.get(2).map_err(|e| e.to_string())?,
                r.get(3).map_err(|e| e.to_string())?,
            ));
        }
    }

    let mut point_stmt = db
        .prepare(
            "SELECT m.display, m.inactive
             FROM tx_vs_member m
             JOIN tx_value_set v ON v.vs_id = m.vs_id
             JOIN tx_system s ON s.sys_id = m.sys_id
             WHERE v.url = ?1 AND s.url = ?2 AND m.code = ?3
             LIMIT 1",
        )
        .map_err(|e| e.to_string())?;

    let mut largest_value_sets = Vec::new();
    for (vs_id, name, url, member_count) in top_vs {
        // Pick a real code near the middle of the ValueSet (not row 0!)
        let offset = (member_count / 2).max(0);
        let (sys_url, code, display): (String, String, Option<String>) = db
            .query_row(
                "SELECT s.url, m.code, m.display
                 FROM tx_vs_member m
                 JOIN tx_system s ON s.sys_id = m.sys_id
                 WHERE m.vs_id = ?1
                 LIMIT 1 OFFSET ?2",
                params![vs_id, offset],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| format!("sample row vs_id={vs_id}: {e}"))?;

        let mut hit_us = Vec::with_capacity(iters);
        for _ in 0..iters {
            let t0 = Instant::now();
            let found: Option<(Option<String>, i64)> = point_stmt
                .query_row(params![&url, &sys_url, &code], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .ok();
            let dt = t0.elapsed().as_secs_f64() * 1_000_000.0;
            if found.is_none() {
                return Err(format!("Expected hit for ({url}, {sys_url}, {code})"));
            }
            hit_us.push(dt);
        }

        let mut miss_us = Vec::with_capacity(iters);
        for _ in 0..iters {
            let t0 = Instant::now();
            let found: Option<(Option<String>, i64)> = point_stmt
                .query_row(params![&url, &sys_url, "__NONEXISTENT_CODE_999999__"], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .ok();
            let dt = t0.elapsed().as_secs_f64() * 1_000_000.0;
            if found.is_some() {
                return Err("Unexpected hit for nonexistent code".to_string());
            }
            miss_us.push(dt);
        }

        hit_us.sort_by(|a, b| a.total_cmp(b));
        let hit_mean = hit_us.iter().sum::<f64>() / hit_us.len().max(1) as f64;
        let hit_p50 = hit_us[hit_us.len() / 2];
        let hit_p95 = hit_us[(hit_us.len() * 95 / 100).min(hit_us.len() - 1)];
        let miss_mean = miss_us.iter().sum::<f64>() / miss_us.len().max(1) as f64;

        largest_value_sets.push(GiantVsBench {
            vs_id,
            name,
            url,
            member_count,
            sample_system: sys_url,
            sample_code: code,
            sample_display: display,
            hit_mean_us: (hit_mean * 100.0).round() / 100.0,
            hit_p50_us: (hit_p50 * 100.0).round() / 100.0,
            hit_p95_us: (hit_p95 * 100.0).round() / 100.0,
            miss_mean_us: (miss_mean * 100.0).round() / 100.0,
        });
    }

    Ok(PackBenchReport {
        sqlite_path: sqlite_path.display().to_string(),
        sqlite_bytes,
        open_ms,
        total_value_sets,
        total_vs_members,
        total_code_systems,
        total_cs_concepts,
        largest_value_sets,
    })
}
