# Backup and restore

## What is backed up
| Data | How | Kept |
|---|---|---|
| Postgres (everything except audio) | Azure automatic backups, point-in-time restore | 35 days |
| Postgres logical export | Weekly `pg_dump` to the `db-exports` container | 90 days |
| Call recordings | Blob versioning + soft delete | 14 days after deletion |
| Secrets | Key Vault soft delete + purge protection | 90 days |

Azure South Africa North has no paired region for Flexible Server geo-backups, so the
weekly export is the off-server copy. It stays in South Africa (POPIA).

## Restore the database to a point in time (most common)
1. Azure portal → the Postgres server → **Restore** → pick the time just before the
   problem → new server name `psql-voxen-production-restore`.
2. Check the restored data: connect with `psql` and look at the orders around that time.
3. Either copy the missing rows back into the live server, or switch the API to the
   restored server by updating the `database-url` secret in Key Vault and restarting the API.
4. Retention erasures (recordings, transcripts, POPIA erase requests) made after the restore
   point must be run again: `select * from privacy_requests where created_at > '<restore time>'`
   lists the erase requests (by hash; ask the supplier for the numbers again).

## Restore from the weekly export
```
az storage blob download --account-name <storage> --container-name db-exports --name <file>.dump --file voxen.dump --auth-mode login
pg_restore --no-owner --dbname "$DATABASE_URL" voxen.dump
```

## Test it
Every quarter: restore to a new server, run `make test` against it, then delete it. Write the
date and result in this file.

| Date | Who | Result |
|---|---|---|
| (not yet: nothing in Azure) | | |
