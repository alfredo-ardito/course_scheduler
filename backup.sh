#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

if [ -f .env ]; then
  set -a
  # shellcheck disable=SC1091
  source .env
  set +a
fi

DB_USER="${POSTGRES_USER:-scheduler_user}"
DB_NAME="${POSTGRES_DB:-course_scheduler}"

mkdir -p ./persist/backups
OUT="./persist/backups/backup_$(date +%Y%m%d_%H%M%S).sql.gz"
docker exec scheduler_db pg_dump -U "$DB_USER" -d "$DB_NAME" | gzip > "$OUT"
echo "Backup saved to $OUT"
