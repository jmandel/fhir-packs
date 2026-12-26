use crate::{intent::*, *};
use pack_builder::leaf;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use tempfile::tempdir;

pub fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
pub fn package_dir(path: &Path) -> PathBuf {
    if path.join("package.json").is_file() {
        path.into()
    } else {
        path.join("package")
    }
}
fn copy_dir(src: &Path, dst: &Path, depth: u8) -> Result<()> {
    if depth > 64 || src.symlink_metadata()?.is_symlink() {
        return Err("unsafe package tree".into());
    }
    fs::create_dir(dst)?;
    for e in src.read_dir()? {
        let e = e?;
        let dest = dst.join(e.file_name());
        let ty = e.file_type()?;
        if ty.is_dir() {
            copy_dir(&e.path(), &dest, depth + 1)?
        } else if ty.is_file() {
            fs::copy(e.path(), dest)?;
        } else {
            return Err("only regular package files allowed".into());
        }
    }
    Ok(())
}
fn unpack(file: &Path, dir: &Path) -> Result<()> {
    let mut tar = tar::Archive::new(
        flate2::read::GzDecoder::new(File::open(file)?).take(2 * 1024 * 1024 * 1024),
    );
    for (i, item) in tar.entries()?.enumerate() {
        let mut item = item?;
        let p = item.path()?.into_owned();
        if i >= 100000
            || !p.starts_with("package")
            || p.components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err("unsafe archive path or too many entries".into());
        }
        let dst = dir.join(p);
        if item.header().entry_type().is_dir() {
            fs::create_dir_all(dst)?
        } else if item.header().entry_type().is_file() {
            fs::create_dir_all(dst.parent().unwrap())?;
            let n = io::copy(&mut item, &mut File::create_new(dst)?)?;
            if n != item.size() {
                return Err("truncated archive".into());
            }
        } else {
            return Err("archive links and special files forbidden".into());
        }
    }
    Ok(())
}
fn download(url: &str, dst: &Path, offline: bool) -> Result<()> {
    if offline || !url.starts_with("https://") {
        return Err(format!("network unavailable for {url}").into());
    }
    let agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(std::time::Duration::from_secs(600)))
        .build()
        .new_agent();
    let r = agent.get(url).call()?;
    if r.status() != 200 {
        return Err("origin did not return 200".into());
    }
    let max = 16u64 << 30;
    if io::copy(
        &mut r.into_body().into_reader().take(max + 1),
        &mut File::create_new(dst)?,
    )? > max
    {
        return Err("download too large".into());
    }
    Ok(())
}
fn descriptor(root: &Path, r: &leaf::LeafBuildReport) -> Result<LeafDescriptor> {
    let raw: String = leaf::inventory(root)?.query_row(
        "SELECT metadata FROM artifact WHERE format=? AND id=? AND version=?",
        rusqlite::params![r.format, r.identity[0], r.identity[1]],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&raw)?)
}
fn compiled(path: &Path, root: &Path, release: &str) -> Result<LeafDescriptor> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let(vid,cs,vs,rel):(String,u32,u32,String)=db.query_row("SELECT vid,cs_rev,vs_rev,fhir FROM manifest WHERE singleton=1 AND format='fhir-pkg-leaf/v1' AND complete=1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let (id, v) = exact(&vid)?;
    if cs != leaf::CS_IMPORTER_REV
        || vs != leaf::VS_IMPORTER_REV
        || leaf::fhir_release_label(&rel) != release
    {
        return Err(format!("unsupported leaf {vid} {rel} importer {cs}/{vs}").into());
    }
    let (file_sha, sqz) = leaf::encode(root, path, false)?;
    Ok(LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_PKG_LEAF.into(),
        identity: [id.into(), v.into()],
        release: release.into(),
        source_kind: "tree-v1".into(),
        source_sha: None,
        builder_sha: leaf::builder_sha_hex(),
        file_sha,
        bytes: sqz.raw_bytes,
        page_bytes: 4096,
        capabilities: vec![
            FORMAT_PKG_LEAF.into(),
            format!("cs-importer/{cs}"),
            format!("vs-importer/{vs}"),
            "compose-graph/1".into(),
        ],
        rights: "local".into(),
        sqz: Some(sqz),
    })
}
pub fn build(
    p: &Project,
    key: &str,
    pkg: Option<&Package>,
    edition: Option<&Edition>,
) -> Result<Local> {
    let temp = tempdir()?;
    let root = temp.path();
    let raw = root.join("source");
    let cas = root.join("output");
    let mut deps = vec![];
    let mut tree = None;
    let (kind, source_sha, desc) = if let Some(e) = edition {
        let path = if let Some(path) = &e.path {
            p.base.join(path)
        } else {
            download(
                e.source.as_deref().ok_or("edition source")?,
                &raw,
                p.tr.is_offline(),
            )?;
            raw
        };
        let sha = digest(&path)?;
        check_pin(&sha, &e.sha256)?;
        let r = leaf::build_edition_descriptor(&path, &cas, &p.intent.release, "local")?;
        if sha != r.file_sha {
            return Err("edition changed during build".into());
        }
        ("edition", sha, descriptor(&cas, &r)?)
    } else {
        let spec = pkg.cloned().unwrap_or_default();
        let (id, v) = exact(key)?;
        let (kind, origin, path) = if let Some(path) = spec.path {
            let path = p.base.join(path);
            if path.is_dir() {
                copy_dir(&package_dir(&path), &root.join("package"), 0)?;
                ("directory", None, None)
            } else {
                fs::copy(path, &raw)?;
                ("sqlite", Some(digest(&raw)?), Some(raw))
            }
        } else {
            if let Some(a) = spec.archive {
                fs::copy(p.base.join(a), &raw)?;
            } else {
                download(
                    &format!("{}/{id}/{v}", p.intent.sources.npm.trim_end_matches('/')),
                    &raw,
                    p.tr.is_offline(),
                )?;
            }
            let sha = digest(&raw)?;
            check_pin(&sha, &spec.sha256)?;
            unpack(&raw, root)?;
            ("tgz", Some(sha), None)
        };
        let desc = if let Some(path) = path {
            compiled(&path, &cas, &p.intent.release)?
        } else {
            let r = leaf::build_package_leaf(root, &cas, None, "local")?;
            tree = Some(r.source_sha.clone());
            descriptor(&cas, &r)?
        };
        if desc.identity != [id, v] || desc.release != p.intent.release {
            return Err(format!(
                "identity or release mismatch {key}: {:?} {}",
                desc.identity, desc.release
            )
            .into());
        }
        let sha = origin.or_else(|| tree.clone()).unwrap();
        check_pin(&sha, &spec.sha256)?;
        let info = desc.sqz.as_ref().unwrap();
        let mut first = vec![0; info.meta_bytes as usize];
        File::open(cas.join(format!("sqz/{}.sqz", info.sha256)))?.read_exact(&mut first)?;
        let (_, bytes) = sqz::metadata(info, &first)?;
        let pack_compose::meta::Projection::Package(m) =
            pack_compose::meta::Projection::decode(&bytes)?
        else {
            return Err("expected package".into());
        };
        deps = m.deps.clone();
        (kind, sha, desc)
    };
    let info = desc.sqz.as_ref().unwrap();
    let sha = &info.sha256;
    p.tr.store().stage_stream_verified(
        &p.tr.store().sqz_path(sha),
        sha,
        info.sqz_bytes,
        File::open(cas.join(format!("sqz/{sha}.sqz")))?,
    )?;
    Ok(Local {
        kind: kind.into(),
        sha256: source_sha,
        tree_sha: tree,
        descriptor: desc,
        deps,
    })
}
