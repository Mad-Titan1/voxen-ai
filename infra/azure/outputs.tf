output "api_url" {
  value = "https://${azurerm_container_app.api.ingress[0].fqdn}"
}

output "dashboard_url" {
  value = "https://${azurerm_container_app.dashboard.ingress[0].fqdn}"
}

output "livekit_public_ip" {
  value = azurerm_public_ip.livekit.ip_address
}

output "key_vault_name" {
  value = azurerm_key_vault.main.name
}

output "key_vault_secret_names" {
  description = "Set each of these with `az keyvault secret set` before the first deploy."
  value       = local.secret_names
}

output "postgres_host" {
  value = azurerm_postgresql_flexible_server.main.fqdn
}

output "postgres_admin_password" {
  value     = random_password.postgres_admin.result
  sensitive = true
}
