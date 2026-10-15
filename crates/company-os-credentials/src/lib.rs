use anyhow::{bail, Context, Result};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};

pub const ACTIVE_COMPANY_SCHEMA: &str = "hsm.company_os.active_company.v1";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BindingPaths {
    pub auth_root: PathBuf,
    pub explicit_binding: Option<PathBuf>,
    pub fallback_binding: PathBuf,
}

impl BindingPaths {
    pub fn new(
        auth_root: impl Into<PathBuf>,
        explicit_binding: Option<PathBuf>,
        fallback_binding: impl Into<PathBuf>,
    ) -> Self {
        Self {
            auth_root: auth_root.into(),
            explicit_binding,
            fallback_binding: fallback_binding.into(),
        }
    }
}

/// Resolve the protected principal binding selected by Company OS state.
pub fn resolve_binding(paths: &BindingPaths, expected_company_id: Option<Uuid>) -> Result<PathBuf> {
    let binding_path = if let Some(path) = &paths.explicit_binding {
        path.clone()
    } else {
        let active_file = paths.auth_root.join("company-os-active-company.env");
        if fs::symlink_metadata(&active_file).is_ok() {
            let metadata = fs::symlink_metadata(&active_file).with_context(|| {
                format!(
                    "inspect active Company OS selection {}",
                    active_file.display()
                )
            })?;
            if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
                bail!("active Company OS selection must be a regular non-symlink file");
            }
            let active = private_file(&active_file).with_context(|| {
                format!("read active Company OS selection {}", active_file.display())
            })?;
            if env_value(&active, "HSM_ACTIVE_COMPANY_SCHEMA").as_deref()
                != Some(ACTIVE_COMPANY_SCHEMA)
            {
                bail!("active Company OS selection has an unsupported schema");
            }
            let active_company_id = env_value(&active, "HSM_COMPANY_ID")
                .ok_or_else(|| anyhow::anyhow!("active Company OS selection has no company id"))?;
            validate_company_id(&active_company_id)
                .context("active Company OS selection has an invalid company id")?;
            paths
                .auth_root
                .join("company-os-tenants")
                .join(format!("{active_company_id}.env"))
        } else {
            paths.fallback_binding.clone()
        }
    };

    if binding_path.to_string_lossy().contains(['\n', '\r']) {
        bail!("Company OS binding path is malformed");
    }
    validate_binding_path(binding_path, expected_company_id)
}

/// Resolve the separately cached worker for an already admitted desktop run.
/// Never substitute the selected human credential when this worker is absent.
pub fn resolve_desktop_agent_binding(
    paths: &BindingPaths,
    company_id: Uuid,
    expected_principal: &str,
) -> Result<PathBuf> {
    if expected_principal.trim().is_empty()
        || expected_principal.len() > 256
        || expected_principal.chars().any(char::is_control)
    {
        bail!("admitted desktop principal is invalid");
    }
    let path = paths
        .auth_root
        .join("company-os-desktop-agents")
        .join(format!("{company_id}.env"));
    let path = validate_binding_path(path, Some(company_id))?;
    let binding = private_file(&path)?;
    if env_value(&binding, "HSM_PRINCIPAL").as_deref() != Some(expected_principal) {
        bail!("desktop worker binding does not match the admitted principal");
    }
    Ok(path)
}

/// Read a protected credential or selector file after checking its ownership,
/// regular-file shape, and owner-only mode.
#[cfg_attr(
    unix,
    expect(
        unsafe_code,
        reason = "effective uid for the credential file owner check"
    )
)]
pub fn private_file(path: &Path) -> Result<String> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("inspect protected file {}", path.display()))?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        bail!("protected credential path is not a regular file");
    }
    #[cfg(unix)]
    {
        if metadata.permissions().mode() & 0o777 != 0o600 {
            bail!("protected credential file must have mode 600");
        }
        // SAFETY: geteuid takes no arguments and cannot fail.
        if metadata.uid() != unsafe { libc::geteuid() } {
            bail!("protected credential file is owned by another user");
        }
    }
    fs::read_to_string(path).context("read protected credential file")
}

pub fn env_value(document: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    document
        .split('\n')
        .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
}

pub fn binding_paths_from_environment(repository_root: &Path) -> Result<BindingPaths> {
    let auth_root = env::var_os("HSM_COMPANY_OS_AUTH_HOME")
        .or_else(|| {
            env::var_os("HOME").map(|home| PathBuf::from(home).join(".hsmii").into_os_string())
        })
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("Company OS auth home is not configured"))?;
    let explicit_binding = env::var_os("HSM_COMPANY_OS_BINDING_FILE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let fallback_binding = env::var_os("HSM_BR_BV_BINDING_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| repository_root.join(".env.br-bv.local"));
    Ok(BindingPaths::new(
        auth_root,
        explicit_binding,
        fallback_binding,
    ))
}

fn validate_binding_path(path: PathBuf, expected_company_id: Option<Uuid>) -> Result<PathBuf> {
    let binding = private_file(&path)
        .with_context(|| format!("read protected Company OS binding {}", path.display()))?;
    let bound_company_id = env_value(&binding, "HSM_COMPANY_ID")
        .ok_or_else(|| anyhow::anyhow!("Company OS principal binding has an invalid company id"))?;
    let bound_company_id = validate_company_id(&bound_company_id)
        .context("Company OS principal binding has an invalid company id")?;
    if expected_company_id.is_some_and(|expected| expected != bound_company_id) {
        bail!("Company OS principal binding does not match the admitted company");
    }
    let principal_token = env_value(&binding, "HSM_PRINCIPAL_TOKEN")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Company OS principal binding has no usable credential"))?;
    if principal_token.contains(['\n', '\r']) {
        bail!("Company OS principal binding has no usable credential");
    }
    Ok(path)
}

fn validate_company_id(value: &str) -> Result<Uuid> {
    let canonical_shape = value.len() == 36
        && value.as_bytes()[8] == b'-'
        && value.as_bytes()[13] == b'-'
        && value.as_bytes()[18] == b'-'
        && value.as_bytes()[23] == b'-'
        && value
            .bytes()
            .enumerate()
            .all(|(index, byte)| matches!(index, 8 | 13 | 18 | 23) || byte.is_ascii_hexdigit());
    if !canonical_shape {
        bail!("invalid UUID shape");
    }
    let id = Uuid::parse_str(value).context("parse UUID")?;
    let version = id.as_bytes()[6] >> 4;
    let variant = id.as_bytes()[8] & 0xc0;
    if !(1..=5).contains(&version) || variant != 0x80 {
        bail!("UUID is not a supported Company OS identifier");
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    const COMPANY_A: &str = "11111111-1111-4111-8111-111111111111";
    const COMPANY_B: &str = "22222222-2222-4222-8222-222222222222";

    fn fixture() -> PathBuf {
        let path = std::env::temp_dir().join(format!("company-os-credentials-{}", Uuid::new_v4()));
        fs::create_dir_all(path.join("company-os-tenants")).unwrap();
        path
    }

    fn write_private(path: &Path, content: &str) {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .unwrap();
        file.write_all(content.as_bytes()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn active_company_selects_matching_private_tenant_binding() {
        let root = fixture();
        let company = Uuid::parse_str(COMPANY_B).unwrap();
        write_private(
            &root.join("company-os-active-company.env"),
            &format!(
                "HSM_ACTIVE_COMPANY_SCHEMA={ACTIVE_COMPANY_SCHEMA}\nHSM_COMPANY_ID={COMPANY_B}\n"
            ),
        );
        let binding = root
            .join("company-os-tenants")
            .join(format!("{COMPANY_B}.env"));
        write_private(
            &binding,
            &format!("HSM_COMPANY_ID={COMPANY_B}\nHSM_PRINCIPAL_TOKEN=principal-b\n"),
        );

        let paths = BindingPaths::new(&root, None, root.join("fallback.env"));
        assert_eq!(resolve_binding(&paths, Some(company)).unwrap(), binding);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn symlinked_active_selection_is_rejected_before_binding_lookup() {
        let root = fixture();
        let real = root.join("active.real");
        write_private(
            &real,
            &format!(
                "HSM_ACTIVE_COMPANY_SCHEMA={ACTIVE_COMPANY_SCHEMA}\nHSM_COMPANY_ID={COMPANY_A}\n"
            ),
        );
        std::os::unix::fs::symlink(&real, root.join("company-os-active-company.env")).unwrap();

        let paths = BindingPaths::new(&root, None, root.join("fallback.env"));
        let error = format!("{:#}", resolve_binding(&paths, None).unwrap_err());
        assert!(error.contains("regular non-symlink"), "{error}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn binding_requires_owner_only_mode_and_usable_principal() {
        let root = fixture();
        let binding = root.join("binding.env");
        write_private(
            &binding,
            &format!("HSM_COMPANY_ID={COMPANY_A}\nHSM_PRINCIPAL_TOKEN=principal-a\n"),
        );
        fs::set_permissions(&binding, fs::Permissions::from_mode(0o644)).unwrap();
        let paths = BindingPaths::new(&root, Some(binding), root.join("fallback.env"));
        let error = format!("{:#}", resolve_binding(&paths, None).unwrap_err());
        assert!(error.contains("mode 600"), "{error}");
        fs::remove_dir_all(root).unwrap();
    }
}
