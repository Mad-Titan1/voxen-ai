# Voxen on Azure (South Africa North)

**Written, not applied.** Nothing in this folder has been run against Azure. Applying it
creates resources that cost money every month. Only do it once a pilot supplier is
signed and Naushad has said "go".

What it creates, all in Johannesburg (`southafricanorth`) so call data stays in South Africa:

| Piece | Azure service |
|---|---|
| Rust API, Next.js dashboard | Container Apps (zone-redundant, 2+ API replicas) |
| Database | PostgreSQL Flexible Server 17, private network only, zone-redundant HA, 35-day backups |
| Job queue cache | Azure Cache for Redis (private endpoint) |
| Recordings, DB exports | Storage account (ZRS, private endpoint, versioning, lifecycle deletes) |
| Secrets | Key Vault (RBAC, purge protection); apps read it with a managed identity |
| LiveKit + SIP, voice agent | 2 Ubuntu 24.04 VMs (encryption at host) |
| Monitoring | Log Analytics, Application Insights health test from Johannesburg, email alert |

## Steps (when it's time)

1. Install the Azure CLI and Terraform 1.9+, then `az login`.
2. Make the state store once (by hand, so Terraform's own state isn't in this stack):
   ```
   az group create -n rg-voxen-tfstate -l southafricanorth
   az storage account create -n <unique name> -g rg-voxen-tfstate -l southafricanorth --sku Standard_ZRS --min-tls-version TLS1_2 --allow-blob-public-access false
   az storage container create -n tfstate --account-name <unique name> --auth-mode login
   ```
3. `cp example.tfvars production.tfvars` and fill it in (no secrets in it).
4. `terraform init -backend-config="resource_group_name=rg-voxen-tfstate" -backend-config="storage_account_name=<unique name>" -backend-config="container_name=tfstate" -backend-config="key=production.tfstate" -backend-config="use_azuread_auth=true"`
5. `terraform plan -var-file=production.tfvars -out tfplan` and read it. Then, only with the go-ahead, `terraform apply tfplan`.
6. Put each secret listed in the `key_vault_secret_names` output into Key Vault:
   `az keyvault secret set --vault-name <kv> --name database-url --value '...'` (and so on).
   The API won't start until `database-url`, `session-secret`, `encryption-key` and
   `agent-service-token` exist.
7. Point DNS (app.voxen..., api.voxen...) at the two Container App URLs and add custom
   domains with managed certificates in the portal.

`terraform validate` passes in CI. `terraform plan` needs Azure credentials, so it runs
only on Naushad's machine (step 5).
