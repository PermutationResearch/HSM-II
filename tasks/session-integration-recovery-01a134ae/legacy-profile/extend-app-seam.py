from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-legacy493-01a134ae/checkout')
f=p/'scripts/company-os-integration-runtime.mjs';s=f.read_text()
s=s.replace('''  for (const key of Object.keys(lanes)) env[key] = process.env[key];''','''  for (const key of Object.keys(lanes)) {
    if (!workflow.legacyFixture || key !== 'HSM_COMPANY_OS_MIGRATION_DATABASE_URL') env[key] = process.env[key];
  }
  assert(!workflow.legacyFixture || !Object.hasOwn(env,'HSM_COMPANY_OS_MIGRATION_DATABASE_URL'), 'legacy app must receive only four capability lanes');''')
s=s.replace("  let backend = start(binary,", "  if (workflow.legacyFixture) assert(/HSM_COMPANY_OS_MIGRATION_DATABASE_URL\\s+UNSET/.test(diagnostic.stdout), 'legacy app migration credential diagnostic must be UNSET');\n  let backend = start(binary,",1)
s=s.replace("passed: true, database: workflow.kind,", "passed: true, database: workflow.kind,\n    legacy_runtime_attestation_four_lanes: workflow.legacyFixture, migration_credentials_omitted: workflow.legacyFixture,",1)
f.write_text(s)
f=p/'scripts/company-os-legacy-profile-rehearsal.mjs';s=f.read_text()
s=s.replace("if (args.length !== 2 || args[0] !== '--build-receipt')", "if (![2,4].includes(args.length) || args[0] !== '--build-receipt' || (args.length===4 && args[2] !== '--app-build-receipt'))")
s=s.replace('--build-receipt EXACT_OWNED_BUILD_RECEIPT\'','--build-receipt EXACT_OWNED_BUILD_RECEIPT [--app-build-receipt EXACT_OWNED_APP_RECEIPT]\'')
a=s.index("const profileDir = 'migration_profiles/legacy493';")
s=s[:a]+'''// Optional full-app proof is independently tied to actual Cargo output and
// the immutable production Console artifact/source subtree. Never guess a cache.
let appBuild;
if (args.length===4) {
  appBuild=JSON.parse(readFileSync(resolve(args[3]),'utf8'));
  if (appBuild.schema!=='hsm.legacy493.actual_app_build.v1' || appBuild.exit_code!==0 || appBuild.source_tree!==build.source_tree) throw new Error('actual successful full app receipt must match the frozen source tree');
  const artifact=resolve(appBuild.binary);
  if (!lstatSync(artifact).isFile() || lstatSync(artifact).isSymbolicLink() || createHash('sha256').update(readFileSync(artifact)).digest('hex')!==appBuild.binary_sha256) throw new Error('full app artifact SHA differs from actual receipt');
  const cargoRows=readFileSync(resolve(appBuild.actual_cargo_stdout),'utf8').split('\\n').flatMap(line=>{try{return [JSON.parse(line)];}catch{return [];}});
  if (!cargoRows.some(row=>row.reason==='compiler-artifact' && row.target?.name==='hsm_console' && row.executable===artifact)) throw new Error('full hsm_console artifact is absent from actual Cargo output');
  const consoleBuild=appBuild.console;
  if (consoleBuild?.exit_code!==0 || !/^[a-f0-9]{40}$/.test(consoleBuild.source_tree ?? '') || !consoleBuild.build_id || !consoleBuild.log || !consoleBuild.production_files_sha256) throw new Error('actual production Console build receipt is required');
  readFileSync(resolve(consoleBuild.log));
  const candidateSubtree=git('rev-parse',`${build.source_tree}:web/company-console`);
  if (git('rev-parse',`${consoleBuild.source_tree}:web/company-console`)!==candidateSubtree || consoleBuild.source_subtree!==candidateSubtree) throw new Error('Console build sources are incompatible with the candidate');
  appBuild.binary=artifact;
  consoleBuild.dir=resolve(consoleBuild.dir);
  for (const required of ['.next/BUILD_ID','.next/build-manifest.json','.next/prerender-manifest.json']) {
    if (!Object.hasOwn(consoleBuild.production_files_sha256,required)) throw new Error('production Console receipt lacks required artifacts');
  }
  for (const [name,pin] of Object.entries(consoleBuild.production_files_sha256)) {
    if (!name.startsWith('.next/') || name.includes('..') || name.includes('\\\\') || !/^[a-f0-9]{64}$/.test(pin)) throw new Error('invalid Console artifact checksum entry');
    const path=join(consoleBuild.dir,name);
    if (!lstatSync(path).isFile() || lstatSync(path).isSymbolicLink() || createHash('sha256').update(readFileSync(path)).digest('hex')!==pin) throw new Error('production Console artifact differs from actual receipt');
  }
  if (readFileSync(join(consoleBuild.dir,'.next/BUILD_ID'),'utf8').trim()!==consoleBuild.build_id) throw new Error('production Console BUILD_ID differs from receipt');
}
''' +s[a:]
s=s.replace("    createDatabase('integration_upgrade');", "    for (const entry of checks.filter(row=>row.kind==='application')) check(entry,'integration_fresh');\n    createDatabase('integration_upgrade');",1)
s=s.replace("    createDatabase('integration_upgrade_ui');", "    for (const entry of checks.filter(row=>row.kind==='application')) check(entry,'integration_upgrade');\n    createDatabase('integration_upgrade_ui');",1)
s=s.replace("    for (const entry of checks.filter(row => row.kind === 'runtime' && (!row.database_kinds || row.database_kinds.includes('upgrade_ui')))) check(entry, 'integration_upgrade_ui');", "    for (const entry of checks.filter(row => row.kind === 'runtime' && (!row.database_kinds || row.database_kinds.includes('upgrade_ui')))) check(entry, 'integration_upgrade_ui');\n    for (const entry of checks.filter(row=>row.kind==='application')) check(entry,'integration_upgrade_ui');")
s=s.replace('''checks: [runtime, { ...runtime, name:''','''checks: [runtime, ...(appBuild ? [{kind:'application',name:'full public runtime through four capability lanes', argv:[process.execPath,join(checkout,'scripts/company-os-integration-runtime.mjs'),'--binary',appBuild.binary,'--console-dir',appBuild.console.dir], timeout_ms:300000}] : []), { ...runtime, name:''')
s=s.replace("const receipt = { schema:", "const applicationGates=gates.filter(gate=>gate.name.includes('application:'));\nconst applicationVerified=Boolean(appBuild) && applicationGates.length===3 && applicationGates.every(gate=>gate.status==='passed');\nif (!failure && appBuild && !applicationVerified) failure='all three public application gates must pass';\nconst receipt = { schema:")
s=s.replace("failure ? 'failed' : 'schema_and_core_rehearsal_passed'", "failure ? 'failed' : applicationVerified ? 'schema_core_and_application_verified' : 'schema_and_core_rehearsal_passed'")
s=s.replace('application_ui_verified:false','application_ui_verified:applicationVerified, full_app_compiler_receipt:appBuild ? resolve(args[3]) : null, legacy_four_lane_application_verified:applicationVerified')
f.write_text(s)
f=p/'docs/company-os/LEGACY493_PROFILE.md';f.write_text(f.read_text()+'''
## Optional full-app receipt

The default runner proves schema/core only. Append `--app-build-receipt /absolute/path/receipt.json` to require all three generated fixtures to pass the existing public app/browser gate after their core data tests. The legacy hsm_console and Next children receive four capability lanes; the diagnostic must report migration URL UNSET. SQL probes keep five explicitly parsed fixture lanes outside the app. No admin/socket seam enters the app environment. Application success is emitted only after all three gates and owned cleanup pass.

The full receipt schema is `hsm.legacy493.actual_app_build.v1`: `exit_code:0`, exact `source_tree`, actual `binary`, fresh `binary_sha256`, and `actual_cargo_stdout` containing that hsm_console artifact. Its `console` object requires actual build `exit_code:0`, `dir`, `build_id`, successful build `log`, actual build `source_tree`, `source_subtree`, and `production_files_sha256`. The Console source subtree must match the frozen candidate; BUILD_ID, build-manifest and prerender-manifest bytes must match the receipt. An existing independently built Console is reusable only with this explicit source/artifact compatibility proof.
''')
