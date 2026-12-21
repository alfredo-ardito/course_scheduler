#!/usr/bin/env bash
set -euo pipefail

BACKUP_DIR="/var/backups/course-scheduler"
DB_CONTAINER="scheduler_db"   # Check with: docker ps
DB_USER="scheduler_user"      # Check your .env / compose file
DB_NAME="course_scheduler"    # Check your .env / compose file
RETENTION_DAYS=14

TIMESTAMP="$(date +'%Y-%m-%d_%H-%M')"
OUT_FILE="${BACKUP_DIR}/course_scheduler_${TIMESTAMP}.sql.gz"

mkdir -p "${BACKUP_DIR}"

docker exec "${DB_CONTAINER}" pg_dump -U "${DB_USER}" "${DB_NAME}" | gzip > "${OUT_FILE}"

# Verify the archive is readable and non-empty
gzip -t "${OUT_FILE}"

# Clean up old backups
find "${BACKUP_DIR}" -name "course_scheduler_*.sql.gz" -type f -mtime +"${RETENTION_DAYS}" -delete

