#!/usr/bin/env bash
# Exercise the packaged binaries and static assets before promoting a digest.
# No registry credentials, database, host mounts or outside network in the container.
set -euo pipefail
image=${1:?expected local image or pulled digest}
sha=${2:?expected source commit}
docker image inspect "$image" --format '{{.Id}} {{.Os}}/{{.Architecture}} user={{.Config.User}} sha={{index .Config.Labels "org.opencontainers.image.revision"}}'
test "$(docker image inspect "$image" --format '{{index .Config.Labels "org.opencontainers.image.revision"}}')" = "$sha"
docker run --pull=never --rm --network none -i -e EXPECTED="$sha" "$image" sh -eu -s <<'SH'
test "$(id -u)" != 0
test "$(id -un)" = hsm
hsm_console --help >/tmp/help
grep -F -- "--migrate-only" /tmp/help
RUST_LOG=off hsm_console --dump-composition >/tmp/composition
node - <<'JS'
const fs=require('node:fs'),assert=require('node:assert/strict'),{createHash}=require('node:crypto');
const result=JSON.parse(fs.readFileSync('/tmp/composition','utf8'));
assert.ok(result.composition && result.digest);
const [header,release,main,...rows]=fs.readFileSync('/etc/company-os-migration-provenance','utf8').trim().split('\n');
assert.equal(header,'hsm.company_os.migration_release.v1');
assert.equal(release,'release_commit\t'+process.env.EXPECTED);
assert.match(main,/^published_main\t[0-9a-f]{40}$/);
const files=fs.readdirSync('migrations').filter(f=>f.endsWith('.sql'));
assert.ok(files.length);
assert.deepEqual(rows.map(line=>line.split('\t')[2]).sort(),files.sort());
for(const row of rows) {
 const [type,version,file,digest]=row.split('\t');
 assert.equal(type,'migration'); assert.equal(file.split('__')[0],version);
 assert.equal(createHash('sha384').update(fs.readFileSync('migrations/'+file)).digest('hex'),digest);
}
console.log('verified migrations',files.length,'and API composition');
JS
cd /app/console
test -s config/company-os-quality-pack.v1.json
test -s "$(find public/vendor/effectcraft -name effectcraft_web_bg.wasm -print -quit)"
asset=$(find .next/static -type f -name '*.js' -print -quit)
test -n "$asset"
HOSTNAME=127.0.0.1 PORT=3050 node server.js >/tmp/next.log 2>&1 &
child=$!
trap 'kill "$child" 2>/dev/null || :; wait "$child" || :' EXIT
for i in $(seq 1 40); do
 if curl -fsS --max-time 3 "http://127.0.0.1:3050/_next/${asset#.next/}" -o /tmp/chunk 2>/dev/null; then break; fi
 kill -0 "$child" 2>/dev/null || { tail -12 /tmp/next.log; exit 1; }
 sleep 1
done
test -s /tmp/chunk || { cat /tmp/next.log; exit 1; }
test "$(sha256sum "$asset"|cut -d' ' -f1)" = "$(sha256sum /tmp/chunk|cut -d' ' -f1)"
code=$(curl --max-time 15 -fsS -o /tmp/page -w '%{http_code}' http://127.0.0.1:3050/)
echo "console root HTTP $code"
case "$code" in 200|301|302|307|308) ;; *) exit 1 ;; esac
echo "standalone console asset checksum matched"
SH
