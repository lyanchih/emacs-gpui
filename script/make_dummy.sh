#!/usr/bin/env bash
# Generate local gpui-data fixtures. Network services are opt-in.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

compose() {
    docker compose -p emacs-gpui-dummy -f dummy/compose.yaml "$@"
}

case "${1:-}" in
    --down) compose down; exit ;;
    --help|-h) echo 'Usage: script/make_dummy.sh [--up | --down]'; exit ;;
    ""|--up) ;;
    *) echo 'Usage: script/make_dummy.sh [--up | --down]' >&2; exit 2 ;;
esac

mkdir -p dummy
stage=$(mktemp -d dummy/.stage.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
cargo run --quiet --locked --example make_dummy -- "$stage"

cat >"$stage/postgres.sql" <<'SQL'
CREATE ROLE demo LOGIN PASSWORD 'demo';
GRANT USAGE ON SCHEMA public TO demo;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO demo;
SQL
cat >"$stage/mysql.sql" <<'SQL'
CREATE USER 'demo'@'%' IDENTIFIED BY 'demo';
GRANT SELECT ON sensors.* TO 'demo'@'%';
SQL
cat >"$stage/mosquitto.conf" <<'CONF'
listener 1883
allow_anonymous true
persistence false
CONF
cat >"$stage/publish.sh" <<'PUB'
#!/bin/sh
set -eu
until mosquitto_pub -h mqtt -t lab/status -m online -r; do sleep 1; done
while :; do
    mosquitto_pub -h mqtt -t lab/packet -f /data/packet.cbor -r
    while IFS= read -r reading; do
        mosquitto_pub -h mqtt -t lab/readings -m "$reading" -r
        sleep 1
    done </data/readings.jsonl
done
PUB
cat >"$stage/compose.yaml" <<'YAML'
services:
  postgres:
    image: postgres:16-alpine
    environment:
      POSTGRES_DB: sensors
      POSTGRES_PASSWORD: local_dummy_admin
    ports: ["127.0.0.1:15432:5432"]
    volumes:
      - pg-data:/var/lib/postgresql/data
      - ./seed.sql:/docker-entrypoint-initdb.d/01-seed.sql:ro
      - ./postgres.sql:/docker-entrypoint-initdb.d/02-demo.sql:ro
    healthcheck:
      test: ["CMD-SHELL", "PGPASSWORD=demo psql -h 127.0.0.1 -U demo -d sensors -c 'SELECT id FROM readings LIMIT 1'"]
      interval: 3s
      timeout: 5s
      retries: 30
  mysql:
    image: mysql:8.4
    environment:
      MYSQL_DATABASE: sensors
      MYSQL_RANDOM_ROOT_PASSWORD: "yes"
      MYSQL_ROOT_HOST: localhost
    ports: ["127.0.0.1:13306:3306"]
    volumes:
      - mysql-data:/var/lib/mysql
      - ./seed.sql:/docker-entrypoint-initdb.d/01-seed.sql:ro
      - ./mysql.sql:/docker-entrypoint-initdb.d/02-demo.sql:ro
    healthcheck:
      test: ["CMD-SHELL", "mysql -h 127.0.0.1 -u demo -pdemo sensors -e 'SELECT id FROM readings LIMIT 1'"]
      interval: 3s
      timeout: 5s
      retries: 30
  mqtt:
    image: eclipse-mosquitto:2
    ports: ["127.0.0.1:11883:1883"]
    volumes:
      - ./mosquitto.conf:/mosquitto/config/mosquitto.conf:ro
    healthcheck:
      test: ["CMD", "mosquitto_pub", "-h", "127.0.0.1", "-t", "health", "-m", "ok"]
      interval: 3s
      timeout: 5s
      retries: 15
  publisher:
    image: eclipse-mosquitto:2
    depends_on:
      mqtt:
        condition: service_healthy
    entrypoint: ["/bin/sh", "/data/publish.sh"]
    restart: on-failure
    volumes:
      - ./publish.sh:/data/publish.sh:ro
      - ./packet.cbor:/data/packet.cbor:ro
      - ./readings.jsonl:/data/readings.jsonl:ro
volumes:
  pg-data:
  mysql-data:
YAML
cat >"$stage/connections.txt" <<'URLS'
postgresql://demo:demo@127.0.0.1:15432/sensors?sslmode=disable
mysql://demo:demo@127.0.0.1:13306/sensors?sslmode=disable
mqtt://127.0.0.1:11883/lab/#
URLS
cat >"$stage/queries.sql" <<'SQL'
SELECT * FROM devices ORDER BY id;
SELECT * FROM alerts ORDER BY id;
SELECT device_id, COUNT(*) AS samples, AVG(temperature) AS mean_temp FROM readings GROUP BY device_id ORDER BY device_id;
SELECT r.recorded_at, d.location, r.temperature FROM readings r JOIN devices d ON d.id = r.device_id ORDER BY r.id DESC LIMIT 20;
SQL

# Keep user edits, even when the generator is run again.
for file in "$stage"/*; do
    dest="dummy/${file##*/}"
    if [[ -e "$dest" || -L "$dest" ]]; then
        echo "Keep   $dest"
    else
        mv -n -- "$file" "$dest"
        echo "Create $dest"
    fi
done
if [[ ${1:-} == --up ]]; then
    compose up -d --wait
    cat dummy/connections.txt
else
    echo 'Open dummy/ files in gpui-data. Add --up to start local SQL and MQTT services.'
fi
