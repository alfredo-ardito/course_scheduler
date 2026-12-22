# Production Deployment Guide

This guide covers deploying **Course & Timetable Scheduler** behind **Nginx Proxy Manager (HTTPS)** with PostgreSQL 16 persisted locally in `./persist/pgdata` and automated daily backups.

---

## 1. Prepare `.env`

Copy `.env.example` to `.env` and set strong, unique values:

```bash
cp .env.example .env
chmod 600 .env
```

Edit `.env`:

```dotenv
POSTGRES_USER=scheduler_user
POSTGRES_PASSWORD=<generate-a-strong-32-char-password>
POSTGRES_DB=course_scheduler
DATABASE_URL=postgres://scheduler_user:<same-password>@scheduler_db:5432/course_scheduler
BIND_ADDR=0.0.0.0:3000
COOKIE_SECURE=true
ADMIN_USERNAME=admin
ADMIN_PASSWORD=<strong-initial-admin-password>
```

> **Note:** If you leave `ADMIN_PASSWORD` empty on a brand-new database, the app generates a strong 20-character random password and prints it **once** in `docker logs scheduler_app`.

---

## 2. Build & Start Production Containers

```bash
mkdir -p ./persist/pgdata ./persist/backups
docker compose -f docker-compose.prod.yml up -d --build
```

Verify both services are healthy:

```bash
docker compose -f docker-compose.prod.yml ps
curl -fsS http://127.0.0.1:3000/health
```

Check first-boot logs (especially if `ADMIN_PASSWORD` was auto-generated):

```bash
docker logs scheduler_app
```

> **Security:** `scheduler_db` is exposed only on the internal Docker bridge network (port `5432` is never published to the host). `scheduler_app` binds only to `127.0.0.1:3000`.

---

## 3. Configure Nginx Proxy Manager (HTTPS)

Choose one of two connection modes:

### Option A — Host Loopback (default `docker-compose.prod.yml`)
If Nginx Proxy Manager runs on the same host with host networking (or via the Docker bridge gateway IP):

1. Open Nginx Proxy Manager → **Hosts → Proxy Hosts → Add Proxy Host**.
2. **Details** tab:
   - **Domain Names:** `scheduler.yourdomain.it`
   - **Scheme:** `http`
   - **Forward Hostname / IP:** `127.0.0.1` (or the host Docker gateway IP if NPM is containerized; prefer Option B below if NPM runs in Docker)
   - **Forward Port:** `3000`
   - Enable **Block Common Exploits** and **Websockets Support**.
3. **SSL** tab:
   - Request a new **Let's Encrypt** SSL certificate.
   - Enable **Force SSL**, **HTTP/2 Support**, and **HSTS Enabled**.

### Option B — Shared Docker Network (Recommended when NPM runs in Docker)
1. In `docker-compose.prod.yml`, uncomment `npm_network` under `networks:` and attach `scheduler_app` to both `internal` and `npm_network` (and remove the host `ports:` mapping if you want zero host ports open).
2. In Nginx Proxy Manager:
   - **Scheme:** `http`
   - **Forward Hostname / IP:** `scheduler_app`
   - **Forward Port:** `3000`
   - Enable **Force SSL**, **HTTP/2 Support**, and **Websockets Support**.

Keep `COOKIE_SECURE=true` in `.env` whenever serving over HTTPS so session cookies are only transmitted over TLS.

---

## 4. User Management

- Sign in at `https://scheduler.yourdomain.it/login` with your admin account.
- Navigate to **Users** (`/users`) in the top navigation bar (visible to `ADMIN` users only) to create `STAFF` or `ADMIN` accounts, reset passwords (which revokes active sessions), or delete accounts.

---

## 5. Automated Daily Backups & 30-Day Retention

Ensure `./backup.sh` is executable:

```bash
chmod +x ./backup.sh
```

Add a daily `crontab` entry (`crontab -e`) running at **02:30** every day and pruning backups older than 30 days:

```cron
30 2 * * * /absolute/path/to/course-scheduler/backup.sh && find /absolute/path/to/course-scheduler/persist/backups -type f -name 'backup_*.sql.gz' -mtime +30 -delete >> /absolute/path/to/course-scheduler/persist/backups/cron.log 2>&1
```

### Restoring from a Backup

```bash
gunzip -c ./persist/backups/backup_YYYYMMDD_HHMMSS.sql.gz | docker exec -i scheduler_db psql -U scheduler_user -d course_scheduler
```
