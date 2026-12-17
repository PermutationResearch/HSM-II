from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-legacy493-01a134ae/checkout/scripts/company-os-legacy-profile-rehearsal.mjs')
s=p.read_text().replace('''      assertUnchanged();
      execute(`${database}''','''      assertUnchanged();
      assertAppUnchanged();
      execute(`${database}''').replace('''      assertUnchanged();
    }
    createDatabase''','''      assertUnchanged();
      assertAppUnchanged();
    }
    createDatabase''')
s=s.replace("const profileDir = 'migration_profiles/legacy493';",'''function assertAppUnchanged() {
  if (!appBuild) return;
  if (createHash('sha256').update(readFileSync(appBuild.binary)).digest('hex')!==appBuild.binary_sha256) throw new Error('app executable changed during verification');
  for (const [name,pin] of Object.entries(appBuild.console.production_files_sha256)) {
    if (createHash('sha256').update(readFileSync(join(appBuild.console.dir,name))).digest('hex')!==pin) throw new Error('production Console artifact changed during verification');
  }
}
const profileDir = 'migration_profiles/legacy493';''')
s=s.replace('const applicationVerified=Boolean(appBuild)', 'const applicationVerified=!failure && Boolean(appBuild)')
p.write_text(s)
