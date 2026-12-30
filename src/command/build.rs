use std::sync::Arc;

use tokio::try_join;

use crate::ext::compress;
use crate::internal_prelude::*;
use crate::{
    compile,
    compile::ChangeSet,
    config::{Config, Project},
    ext::fs,
    signal::Outcome,
};

pub async fn build_all(conf: &Config) -> Result<()> {
    let mut first_failed_project = None;

    for proj in &conf.projects {
        debug!("Building project: {}, {}", proj.name, proj.working_dir);
        if !build_proj(proj).await? && first_failed_project.is_none() {
            first_failed_project = Some(proj);
        }
    }

    if let Some(proj) = first_failed_project {
        Err(eyre!("Failed to build {}", proj.name))
    } else {
        Ok(())
    }
}

async fn build_frontend(proj: &Arc<Project>, changes: &ChangeSet) -> Result<bool> {
    let front_hdl = compile::front(proj, changes).await;
    let assets_hdl = compile::assets(proj, changes).await;
    let style_hdl = compile::style(proj, changes).await;

    let (front, assets, style) = try_join!(front_hdl, assets_hdl, style_hdl)?;

    for (task, result) in [("front", front), ("assets", assets), ("style", style)] {
        match result.wrap_err_with(|| format!("{}: {task} failed", proj.name))? {
            Outcome::Success(_) => {}
            Outcome::Stopped => return Ok(false),
            Outcome::Failed => {
                error!("Build {}: {task} failed", proj.name);
                return Ok(false);
            }
        }
    }

    if proj.hash_files {
        let proj = proj.clone();
        tokio::task::spawn_blocking(move || compile::add_hashes_to_site(&proj)).await??;
    }

    // it is important to do the precompression of the static files before building the
    // server to make it possible to include them as assets into the binary itself
    if proj.release && proj.precompress {
        compress::compress_static_files(proj.site.root_dir.clone().into()).await?;
        if let Some(pkg_root) = proj.site.pkg_root_outside(&proj.working_dir) {
            compress::compress_static_files(pkg_root.as_std_path().to_path_buf()).await?;
        }
    }

    Ok(true)
}

/// Build the project. Returns true if the build was successful
pub async fn build_proj(proj: &Arc<Project>) -> Result<bool> {
    let changes = ChangeSet::all_changes();
    let needs_frontend = !proj.server_only;
    let needs_server = !proj.frontend_only;

    // A separate pkg root can hold hashed output from the previous build.
    if needs_frontend {
        if let Some(pkg_root) = proj.site.pkg_root_outside(&proj.working_dir) {
            fs::rm_dir_content(pkg_root).await.dot()?;
        }
    }
    if !proj.site.root_dir.exists() {
        fs::create_dir_all(&proj.site.root_dir).await.dot()?;
    } else if needs_frontend {
        // only delete the existing frontend build content if we're rebuilding it, not for a
        // server-only build
        fs::rm_dir_content(&proj.site.root_dir).await.dot()?;
    }

    // The server reads the hash file at runtime, but may embed precompressed assets.
    let can_parallelize = !(proj.release && proj.precompress);

    if can_parallelize && needs_frontend && needs_server {
        let server_hdl = compile::server(proj, &changes).await;
        let server = async { server_hdl.await.map_err(Error::from) };

        let (frontend_ok, server) = try_join!(build_frontend(proj, &changes), server)?;

        if !frontend_ok || !server?.is_success() {
            return Ok(false);
        }
    } else {
        if needs_frontend && !build_frontend(proj, &changes).await? {
            return Ok(false);
        }
        if needs_server && !compile::server(proj, &changes).await.await??.is_success() {
            return Ok(false);
        }
    }

    Ok(true)
}
