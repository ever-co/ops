#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# First start of the self-host Postgres: the four Ever Ops roles of data-model §1, the
# database `ever_ops` owned by ever_ops_owner, and the extensions the `core_preflight` migration asserts
# (D2/D12).
# Runs once, on an empty data directory (docker-entrypoint-initdb.d).
set -euo pipefail

psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" \
  -v owner_pw="$EVER_OPS_DB_OWNER_PASSWORD" -v app_pw="$EVER_OPS_DB_APP_PASSWORD" \
  -v worker_pw="$EVER_OPS_DB_WORKER_PASSWORD" -v ro_pw="$EVER_OPS_DB_RO_PASSWORD" <<'SQL'
CREATE ROLE ever_ops_owner LOGIN PASSWORD :'owner_pw';
CREATE ROLE ever_ops_app LOGIN PASSWORD :'app_pw';
CREATE ROLE ever_ops_worker LOGIN BYPASSRLS PASSWORD :'worker_pw';
CREATE ROLE ever_ops_ro LOGIN BYPASSRLS PASSWORD :'ro_pw';
CREATE DATABASE ever_ops OWNER ever_ops_owner;
GRANT CONNECT ON DATABASE ever_ops TO ever_ops_app, ever_ops_worker, ever_ops_ro;
SQL

psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname ever_ops <<'SQL'
CREATE EXTENSION IF NOT EXISTS citext;
CREATE EXTENSION IF NOT EXISTS btree_gist;
SQL
