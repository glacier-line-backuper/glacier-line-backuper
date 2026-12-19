#!/bin/sh
set -eu

mkdir -p "${GLB_BACKUP_DIR:-/backup}" "${GLB_COLLECTOR_DIR:-/config/collector}"
exec /usr/local/bin/glb-server
