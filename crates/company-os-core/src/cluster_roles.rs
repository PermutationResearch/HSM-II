//! The canonical Company OS cluster role graph.
//!
//! Backup and restore both depend on this graph: backup refuses to capture a
//! cluster whose roles have drifted, and restore refuses a target whose
//! restored roles do not match. Both once carried their own verbatim copy of
//! the attribute table, the membership options, and the DDL, in shell. Three
//! copies of a security-relevant invariant is three chances for them to
//! disagree, so the graph is defined once, here, and the DDL that ships inside
//! a backup artifact is generated from the same definition that verifies it.
//!
//! Attributes are the eight `pg_roles` columns the shell implementations
//! compared, in the same order, so a drift that the old scripts caught is still
//! caught: `rolcanlogin, rolinherit, rolsuper, rolcreatedb, rolcreaterole,
//! rolreplication, rolbypassrls, rolconnlimit`.

use sqlx::{PgPool, Row};

/// `pg_roles` boolean rendering, matching `psql -At` output so drift messages
/// read the same as the shell implementations operators already know.
fn flag(value: bool) -> char {
    if value {
        't'
    } else {
        'f'
    }
}

/// One canonical role and the exact attributes it must have.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanonicalRole {
    pub name: &'static str,
    pub login: bool,
    pub inherit: bool,
    pub superuser: bool,
    pub createdb: bool,
    pub createrole: bool,
    pub replication: bool,
    pub bypassrls: bool,
    pub connection_limit: i32,
}

impl CanonicalRole {
    /// The shell implementations' `psql -At -F '|'` comparison string. Kept so
    /// a drift message names the same shape operators already recognise.
    pub fn attribute_signature(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            flag(self.login),
            flag(self.inherit),
            flag(self.superuser),
            flag(self.createdb),
            flag(self.createrole),
            flag(self.replication),
            flag(self.bypassrls),
            self.connection_limit
        )
    }

    fn ddl(&self) -> String {
        let mut sql = format!("CREATE ROLE {} ", self.name);
        sql.push_str(if self.login { "LOGIN " } else { "NOLOGIN " });
        sql.push_str(if self.inherit {
            "INHERIT "
        } else {
            "NOINHERIT "
        });
        sql.push_str(if self.superuser {
            "SUPERUSER "
        } else {
            "NOSUPERUSER "
        });
        sql.push_str(if self.createdb {
            "CREATEDB "
        } else {
            "NOCREATEDB "
        });
        sql.push_str(if self.createrole {
            "CREATEROLE "
        } else {
            "NOCREATEROLE "
        });
        sql.push_str(if self.replication {
            "REPLICATION "
        } else {
            "NOREPLICATION "
        });
        sql.push_str(if self.bypassrls {
            "BYPASSRLS "
        } else {
            "NOBYPASSRLS "
        });
        sql.push_str(&format!("CONNECTION LIMIT {}", self.connection_limit));
        // The login role ships locked: a portable artifact must never carry a
        // usable credential.
        if self.login {
            sql.push_str(" PASSWORD NULL");
        }
        sql.push(';');
        sql
    }
}

/// One canonical `GRANT <granted> TO <member>` and its options.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanonicalMembership {
    pub granted: &'static str,
    pub member: &'static str,
    pub admin_option: bool,
    pub inherit_option: bool,
    pub set_option: bool,
}

impl CanonicalMembership {
    fn ddl(&self) -> String {
        fn opt(value: bool) -> &'static str {
            if value {
                "TRUE"
            } else {
                "FALSE"
            }
        }
        format!(
            "GRANT {} TO {} WITH ADMIN {}, INHERIT {}, SET {};",
            self.granted,
            self.member,
            opt(self.admin_option),
            opt(self.inherit_option),
            opt(self.set_option)
        )
    }

    fn signature(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.granted,
            self.member,
            flag(self.admin_option),
            flag(self.inherit_option),
            flag(self.set_option)
        )
    }
}

const fn role(
    name: &'static str,
    login: bool,
    inherit: bool,
    bypassrls: bool,
    connection_limit: i32,
) -> CanonicalRole {
    CanonicalRole {
        name,
        login,
        inherit,
        superuser: false,
        createdb: false,
        createrole: false,
        replication: false,
        bypassrls,
        connection_limit,
    }
}

/// Every cluster role referenced by the canonical dump ACL/ownership graph.
///
/// `hsm_admin` is intentionally NOLOGIN + BYPASSRLS; the broker login is
/// intentionally the only LOGIN and ships with a NULL password.
pub const CANONICAL_ROLES: [CanonicalRole; 12] = [
    role("hsm_admin", false, true, true, -1),
    role("hsm_company_migration_owner", false, true, false, -1),
    role("hsm_company_runtime", false, true, false, -1),
    role("hsm_company_human_exchange", false, true, false, -1),
    role("hsm_company_executor", false, true, false, -1),
    role("hsm_company_reconciler", false, true, false, -1),
    role("hsm_company_readonly", false, true, false, -1),
    role("hsm_vcs_ledger_owner", false, false, false, -1),
    role("hsm_vcs_ledger_client", false, false, false, -1),
    role("hsm_vcs_broker", false, false, false, -1),
    role("hsm_vcs_broker_login", true, false, false, 4),
    role("hsm_review_ledger_owner", false, false, false, -1),
];

/// The canonical membership graph, ordered by (granted, member) so the
/// comparison against `ORDER BY 1,2` is positional and total.
pub const CANONICAL_MEMBERSHIPS: [CanonicalMembership; 5] = [
    CanonicalMembership {
        granted: "hsm_review_ledger_owner",
        member: "hsm_company_migration_owner",
        admin_option: true,
        inherit_option: true,
        set_option: true,
    },
    CanonicalMembership {
        granted: "hsm_vcs_broker",
        member: "hsm_company_migration_owner",
        admin_option: true,
        inherit_option: true,
        set_option: true,
    },
    CanonicalMembership {
        granted: "hsm_vcs_broker",
        member: "hsm_vcs_broker_login",
        admin_option: false,
        inherit_option: false,
        set_option: true,
    },
    CanonicalMembership {
        granted: "hsm_vcs_ledger_client",
        member: "hsm_company_migration_owner",
        admin_option: true,
        inherit_option: true,
        set_option: true,
    },
    CanonicalMembership {
        granted: "hsm_vcs_ledger_owner",
        member: "hsm_company_migration_owner",
        admin_option: true,
        inherit_option: true,
        set_option: true,
    },
];

pub fn role_names() -> Vec<&'static str> {
    CANONICAL_ROLES.iter().map(|role| role.name).collect()
}

/// The portable role artifact shipped beside a data dump.
///
/// Contains no passwords and no roles outside the canonical graph.
pub fn role_ddl() -> String {
    let mut out = String::from(
        "-- Canonical Company OS cluster role graph. Contains no passwords or unrelated roles.\n",
    );
    for role in CANONICAL_ROLES {
        out.push_str(&role.ddl());
        out.push('\n');
    }
    for membership in CANONICAL_MEMBERSHIPS {
        out.push_str(&membership.ddl());
        out.push('\n');
    }
    out
}

#[derive(Debug)]
pub enum RoleGraphError {
    Database(sqlx::Error),
    /// A role is absent or carries attributes the graph does not allow.
    RoleDrift {
        role: &'static str,
        expected: String,
        actual: String,
    },
    /// The membership graph or its options have drifted.
    MembershipDrift {
        expected: String,
        actual: String,
    },
}

impl std::fmt::Display for RoleGraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(f, "cluster role inspection failed: {error}"),
            Self::RoleDrift {
                role,
                expected,
                actual,
            } => write!(
                f,
                "canonical role missing or has unsafe attribute drift: {role} (expected {expected}, got {})",
                if actual.is_empty() { "missing" } else { actual }
            ),
            Self::MembershipDrift { expected, actual } => write!(
                f,
                "canonical role membership graph/options have drifted\nexpected:\n{expected}\nactual:\n{actual}"
            ),
        }
    }
}

impl std::error::Error for RoleGraphError {}

impl From<sqlx::Error> for RoleGraphError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

/// Verify a live cluster against the canonical graph.
///
/// Refuses on the first drift, the same fail-closed order the shell
/// implementations used: every role's attributes, then the membership graph.
pub async fn verify_cluster_roles(pool: &PgPool) -> Result<(), RoleGraphError> {
    for expected in CANONICAL_ROLES {
        let row = sqlx::query(
            "SELECT rolcanlogin,rolinherit,rolsuper,rolcreatedb,rolcreaterole,\
                    rolreplication,rolbypassrls,rolconnlimit \
             FROM pg_roles WHERE rolname=$1",
        )
        .bind(expected.name)
        .fetch_optional(pool)
        .await?;
        let actual = match row {
            None => String::new(),
            Some(row) => {
                format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}",
                    flag(row.get::<bool, _>(0)),
                    flag(row.get::<bool, _>(1)),
                    flag(row.get::<bool, _>(2)),
                    flag(row.get::<bool, _>(3)),
                    flag(row.get::<bool, _>(4)),
                    flag(row.get::<bool, _>(5)),
                    flag(row.get::<bool, _>(6)),
                    row.get::<i32, _>(7)
                )
            }
        };
        let signature = expected.attribute_signature();
        if actual != signature {
            return Err(RoleGraphError::RoleDrift {
                role: expected.name,
                expected: signature,
                actual,
            });
        }
    }

    let names = role_names();
    let rows = sqlx::query(
        "SELECT granted.rolname, member.rolname, \
                bool_or(am.admin_option), bool_or(am.inherit_option), bool_or(am.set_option) \
           FROM pg_auth_members am \
           JOIN pg_roles granted ON granted.oid=am.roleid \
           JOIN pg_roles member ON member.oid=am.member \
          WHERE granted.rolname = ANY($1) AND member.rolname = ANY($1) \
          GROUP BY granted.rolname, member.rolname \
          ORDER BY 1,2",
    )
    .bind(&names)
    .fetch_all(pool)
    .await?;
    let actual = rows
        .iter()
        .map(|row| {
            format!(
                "{}|{}|{}|{}|{}",
                row.get::<String, _>(0),
                row.get::<String, _>(1),
                flag(row.get::<bool, _>(2)),
                flag(row.get::<bool, _>(3)),
                flag(row.get::<bool, _>(4))
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let expected = CANONICAL_MEMBERSHIPS
        .iter()
        .map(CanonicalMembership::signature)
        .collect::<Vec<_>>()
        .join("\n");
    if actual != expected {
        return Err(RoleGraphError::MembershipDrift { expected, actual });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exact artifact the shell implementation emitted. If the generated
    /// DDL ever stops matching this, a restore from an older backup and a
    /// restore from a new one would build different clusters.
    const SHELL_ROLE_DDL: &str = concat!(
        "-- Canonical Company OS cluster role graph. Contains no passwords or unrelated roles.\n",
        "CREATE ROLE hsm_admin NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION BYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_company_migration_owner NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_company_runtime NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_company_human_exchange NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_company_executor NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_company_reconciler NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_company_readonly NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_vcs_broker NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD NULL;\n",
        "CREATE ROLE hsm_review_ledger_owner NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;\n",
        "GRANT hsm_review_ledger_owner TO hsm_company_migration_owner WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;\n",
        "GRANT hsm_vcs_broker TO hsm_company_migration_owner WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;\n",
        "GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH ADMIN FALSE, INHERIT FALSE, SET TRUE;\n",
        "GRANT hsm_vcs_ledger_client TO hsm_company_migration_owner WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;\n",
        "GRANT hsm_vcs_ledger_owner TO hsm_company_migration_owner WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;\n",
    );

    #[test]
    fn generated_role_ddl_is_byte_identical_to_the_shell_artifact() {
        assert_eq!(role_ddl(), SHELL_ROLE_DDL);
    }

    #[test]
    fn attribute_signatures_match_the_shell_expectations() {
        let by_name = |name: &str| {
            CANONICAL_ROLES
                .iter()
                .find(|role| role.name == name)
                .expect("canonical role")
                .attribute_signature()
        };
        assert_eq!(by_name("hsm_admin"), "f|t|f|f|f|f|t|-1");
        for name in [
            "hsm_company_migration_owner",
            "hsm_company_runtime",
            "hsm_company_human_exchange",
            "hsm_company_executor",
            "hsm_company_reconciler",
            "hsm_company_readonly",
        ] {
            assert_eq!(by_name(name), "f|t|f|f|f|f|f|-1", "{name}");
        }
        for name in [
            "hsm_vcs_ledger_owner",
            "hsm_vcs_ledger_client",
            "hsm_vcs_broker",
            "hsm_review_ledger_owner",
        ] {
            assert_eq!(by_name(name), "f|f|f|f|f|f|f|-1", "{name}");
        }
        assert_eq!(by_name("hsm_vcs_broker_login"), "t|f|f|f|f|f|f|4");
    }

    #[test]
    fn only_the_broker_login_may_log_in_and_it_ships_locked() {
        let logins: Vec<_> = CANONICAL_ROLES
            .iter()
            .filter(|role| role.login)
            .map(|role| role.name)
            .collect();
        assert_eq!(logins, vec!["hsm_vcs_broker_login"]);
        assert!(role_ddl().contains("hsm_vcs_broker_login LOGIN"));
        assert!(role_ddl().contains("CONNECTION LIMIT 4 PASSWORD NULL"));
        assert_eq!(role_ddl().matches("PASSWORD").count(), 1);
        assert!(!CANONICAL_ROLES.iter().any(|role| role.superuser));
    }

    #[test]
    fn exactly_one_role_may_bypass_row_level_security() {
        let bypass: Vec<_> = CANONICAL_ROLES
            .iter()
            .filter(|role| role.bypassrls)
            .map(|role| role.name)
            .collect();
        assert_eq!(bypass, vec!["hsm_admin"]);
    }

    #[test]
    fn membership_signatures_match_the_shell_expectations() {
        let rendered = CANONICAL_MEMBERSHIPS
            .iter()
            .map(CanonicalMembership::signature)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            rendered,
            "hsm_review_ledger_owner|hsm_company_migration_owner|t|t|t\n\
             hsm_vcs_broker|hsm_company_migration_owner|t|t|t\n\
             hsm_vcs_broker|hsm_vcs_broker_login|f|f|t\n\
             hsm_vcs_ledger_client|hsm_company_migration_owner|t|t|t\n\
             hsm_vcs_ledger_owner|hsm_company_migration_owner|t|t|t"
        );
    }
}
