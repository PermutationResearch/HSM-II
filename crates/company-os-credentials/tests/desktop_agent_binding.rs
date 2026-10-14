use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};
use uuid::Uuid;

const COMPANY: &str = "11111111-1111-4111-8111-111111111111";
const PRINCIPAL: &str = "zeron-desktop-0123456789abcdef0123";
const SECRET: &str = "hsmp_test_must_never_be_printed";

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("desktop-binding-{}", Uuid::new_v4()));
        fs::create_dir_all(root.join("company-os-desktop-agents")).unwrap();
        fs::create_dir_all(root.join("company-os-tenants")).unwrap();
        let f = Self(root);
        f.write("company-os-active-company.env", &format!("HSM_ACTIVE_COMPANY_SCHEMA=hsm.company_os.active_company.v1\nHSM_COMPANY_ID={COMPANY}\n"));
        f.write(
            &format!("company-os-tenants/{COMPANY}.env"),
            &format!("HSM_COMPANY_ID={COMPANY}\nHSM_PRINCIPAL_TOKEN=hsmp_human\n"),
        );
        f
    }
    fn write(&self, name: &str, body: &str) {
        let p = self.0.join(name);
        fs::write(&p, body).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn agent_path(&self) -> PathBuf {
        self.0
            .join(format!("company-os-desktop-agents/{COMPANY}.env"))
    }
    fn run(&self) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_company-os-credentials"))
            .args([
                "resolve-binding",
                COMPANY,
                "--desktop-agent-principal",
                PRINCIPAL,
            ])
            .env("HSM_COMPANY_OS_AUTH_HOME", &self.0)
            .env_remove("HSM_COMPANY_OS_BINDING_FILE")
            .output()
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn desktop_sidecar_resolves_its_admitted_worker_without_replacing_human_selection() {
    let f = Fixture::new();
    f.write(
        &format!("company-os-desktop-agents/{COMPANY}.env"),
        &format!(
            "HSM_COMPANY_ID={COMPANY}\nHSM_PRINCIPAL={PRINCIPAL}\nHSM_PRINCIPAL_TOKEN={SECRET}\n"
        ),
    );
    let r = f.run();
    assert!(
        r.status.success(),
        "task binding lookup failed: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    assert_eq!(
        String::from_utf8(r.stdout).unwrap().trim(),
        f.agent_path().to_str().unwrap()
    );
    assert!(
        fs::read_to_string(f.0.join(format!("company-os-tenants/{COMPANY}.env")))
            .unwrap()
            .contains("HSM_PRINCIPAL_TOKEN=hsmp_human")
    );
    assert!(!String::from_utf8_lossy(&r.stderr).contains(SECRET));
}

#[test]
fn desktop_sidecar_refuses_a_missing_or_different_worker_without_human_fallback() {
    let f = Fixture::new();
    assert!(
        !f.run().status.success(),
        "missing worker must not fall back to human token"
    );
    f.write(
        &format!("company-os-desktop-agents/{COMPANY}.env"),
        &format!(
            "HSM_COMPANY_ID={COMPANY}\nHSM_PRINCIPAL=other-worker\nHSM_PRINCIPAL_TOKEN={SECRET}\n"
        ),
    );
    let r = f.run();
    assert!(!r.status.success(), "worker identity mismatch must fail");
    assert!(r.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&r.stderr).contains(SECRET));
}

#[test]
fn desktop_sidecar_refuses_a_readable_worker_secret() {
    let f = Fixture::new();
    f.write(
        &format!("company-os-desktop-agents/{COMPANY}.env"),
        &format!(
            "HSM_COMPANY_ID={COMPANY}\nHSM_PRINCIPAL={PRINCIPAL}\nHSM_PRINCIPAL_TOKEN={SECRET}\n"
        ),
    );
    fs::set_permissions(f.agent_path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        !f.run().status.success(),
        "worker credential must remain owner-only"
    );
}
