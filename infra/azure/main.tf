locals {
  name = "voxen-${var.environment}"
  tags = {
    app         = "voxen"
    environment = var.environment
    managed_by  = "terraform"
    data        = "popia-personal"
  }
}

data "azurerm_client_config" "current" {}

resource "random_string" "suffix" {
  length  = 5
  upper   = false
  special = false
}

resource "azurerm_resource_group" "main" {
  name     = "rg-${local.name}"
  location = var.location
  tags     = local.tags
}

# ---------- network ----------

resource "azurerm_virtual_network" "main" {
  name                = "vnet-${local.name}"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  address_space       = ["10.40.0.0/16"]
  tags                = local.tags
}

resource "azurerm_subnet" "apps" {
  name                 = "snet-apps"
  resource_group_name  = azurerm_resource_group.main.name
  virtual_network_name = azurerm_virtual_network.main.name
  address_prefixes     = ["10.40.0.0/23"]
  delegation {
    name = "container-apps"
    service_delegation {
      name    = "Microsoft.App/environments"
      actions = ["Microsoft.Network/virtualNetworks/subnets/join/action"]
    }
  }
}

resource "azurerm_subnet" "db" {
  name                 = "snet-db"
  resource_group_name  = azurerm_resource_group.main.name
  virtual_network_name = azurerm_virtual_network.main.name
  address_prefixes     = ["10.40.2.0/24"]
  service_endpoints    = ["Microsoft.Storage"]
  delegation {
    name = "postgres"
    service_delegation {
      name    = "Microsoft.DBforPostgreSQL/flexibleServers"
      actions = ["Microsoft.Network/virtualNetworks/subnets/join/action"]
    }
  }
}

resource "azurerm_subnet" "voice" {
  name                 = "snet-voice"
  resource_group_name  = azurerm_resource_group.main.name
  virtual_network_name = azurerm_virtual_network.main.name
  address_prefixes     = ["10.40.3.0/24"]
}

resource "azurerm_subnet" "private_endpoints" {
  name                 = "snet-pe"
  resource_group_name  = azurerm_resource_group.main.name
  virtual_network_name = azurerm_virtual_network.main.name
  address_prefixes     = ["10.40.4.0/24"]
}

# ---------- logs ----------

resource "azurerm_log_analytics_workspace" "main" {
  name                = "log-${local.name}"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  sku                 = "PerGB2018"
  retention_in_days   = 30
  tags                = local.tags
}

# ---------- secrets ----------

resource "azurerm_key_vault" "main" {
  name                       = "kv-voxen-${var.environment == "production" ? "prd" : "stg"}-${random_string.suffix.result}"
  location                   = azurerm_resource_group.main.location
  resource_group_name        = azurerm_resource_group.main.name
  tenant_id                  = data.azurerm_client_config.current.tenant_id
  sku_name                   = "standard"
  rbac_authorization_enabled = true
  purge_protection_enabled   = true
  soft_delete_retention_days = 90
  tags                       = local.tags
}

resource "azurerm_user_assigned_identity" "apps" {
  name                = "id-${local.name}-apps"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  tags                = local.tags
}

resource "azurerm_role_assignment" "apps_read_secrets" {
  scope                = azurerm_key_vault.main.id
  role_definition_name = "Key Vault Secrets User"
  principal_id         = azurerm_user_assigned_identity.apps.principal_id
}

# The values are set by hand in the portal or with `az keyvault secret set` (README
# step 4), never in Terraform, so they are not in state. These are the names.
locals {
  secret_names = [
    "database-url", "session-secret", "encryption-key", "agent-service-token",
    "livekit-api-key", "livekit-api-secret", "azure-speech-key", "anthropic-api-key",
    "whatsapp-access-token", "whatsapp-app-secret", "whatsapp-verify-token", "resend-api-key",
    "sage-za-api-key", "xero-client-secret", "paystack-secret-key", "yoco-secret-key",
    "yoco-webhook-secret", "sentry-dsn",
  ]
}

# ---------- database ----------

resource "azurerm_private_dns_zone" "postgres" {
  name                = "voxen.postgres.database.azure.com"
  resource_group_name = azurerm_resource_group.main.name
  tags                = local.tags
}

resource "azurerm_private_dns_zone_virtual_network_link" "postgres" {
  name                  = "postgres-link"
  resource_group_name   = azurerm_resource_group.main.name
  private_dns_zone_name = azurerm_private_dns_zone.postgres.name
  virtual_network_id    = azurerm_virtual_network.main.id
}

resource "random_password" "postgres_admin" {
  length  = 32
  special = false
}

resource "azurerm_postgresql_flexible_server" "main" {
  name                          = "psql-${local.name}-${random_string.suffix.result}"
  location                      = azurerm_resource_group.main.location
  resource_group_name           = azurerm_resource_group.main.name
  version                       = "17"
  sku_name                      = var.postgres_sku
  storage_mb                    = 65536
  backup_retention_days         = 35
  geo_redundant_backup_enabled  = false # no paired SA region with Flexible Server geo-backup; see runbook
  delegated_subnet_id           = azurerm_subnet.db.id
  private_dns_zone_id           = azurerm_private_dns_zone.postgres.id
  public_network_access_enabled = false
  administrator_login           = "voxen_admin"
  administrator_password        = random_password.postgres_admin.result
  zone                          = "1"
  high_availability {
    mode                      = "ZoneRedundant"
    standby_availability_zone = "2"
  }
  maintenance_window {
    day_of_week  = 0
    start_hour   = 1
    start_minute = 0
  }
  tags       = local.tags
  depends_on = [azurerm_private_dns_zone_virtual_network_link.postgres]

  lifecycle {
    prevent_destroy = true
  }
}

resource "azurerm_postgresql_flexible_server_database" "voxen" {
  name      = "voxen"
  server_id = azurerm_postgresql_flexible_server.main.id
  charset   = "UTF8"
  collation = "en_US.utf8"
}

resource "azurerm_postgresql_flexible_server_configuration" "extensions" {
  name      = "azure.extensions"
  server_id = azurerm_postgresql_flexible_server.main.id
  value     = "PG_TRGM,FUZZYSTRMATCH,PGCRYPTO,UNACCENT"
}

resource "azurerm_postgresql_flexible_server_configuration" "require_tls" {
  name      = "require_secure_transport"
  server_id = azurerm_postgresql_flexible_server.main.id
  value     = "on"
}

# ---------- redis ----------

resource "azurerm_redis_cache" "main" {
  name                          = "redis-${local.name}-${random_string.suffix.result}"
  location                      = azurerm_resource_group.main.location
  resource_group_name           = azurerm_resource_group.main.name
  capacity                      = 1
  family                        = "C"
  sku_name                      = "Standard"
  minimum_tls_version           = "1.2"
  non_ssl_port_enabled          = false
  public_network_access_enabled = false
  tags                          = local.tags
}

resource "azurerm_private_endpoint" "redis" {
  name                = "pe-redis-${local.name}"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  subnet_id           = azurerm_subnet.private_endpoints.id
  private_service_connection {
    name                           = "redis"
    private_connection_resource_id = azurerm_redis_cache.main.id
    subresource_names              = ["redisCache"]
    is_manual_connection           = false
  }
  tags = local.tags
}

# ---------- storage (call recordings, invoice PDFs, backups) ----------

resource "azurerm_storage_account" "main" {
  name                            = "stvoxen${var.environment == "production" ? "prd" : "stg"}${random_string.suffix.result}"
  location                        = azurerm_resource_group.main.location
  resource_group_name             = azurerm_resource_group.main.name
  account_tier                    = "Standard"
  account_replication_type        = "ZRS"
  min_tls_version                 = "TLS1_2"
  allow_nested_items_to_be_public = false
  shared_access_key_enabled       = false
  public_network_access_enabled   = false
  https_traffic_only_enabled      = true
  blob_properties {
    versioning_enabled = true
    delete_retention_policy {
      days = 14
    }
    container_delete_retention_policy {
      days = 14
    }
  }
  tags = local.tags
}

resource "azurerm_storage_container" "recordings" {
  name                  = "recordings"
  storage_account_id    = azurerm_storage_account.main.id
  container_access_type = "private"
}

resource "azurerm_storage_container" "backups" {
  name                  = "db-exports"
  storage_account_id    = azurerm_storage_account.main.id
  container_access_type = "private"
}

resource "azurerm_storage_management_policy" "retention" {
  storage_account_id = azurerm_storage_account.main.id
  rule {
    name    = "recordings-safety-net"
    enabled = true
    filters {
      prefix_match = ["recordings/"]
      blob_types   = ["blockBlob"]
    }
    actions {
      base_blob {
        delete_after_days_since_creation_greater_than = var.recording_retention_days
      }
      version {
        delete_after_days_since_creation = 14
      }
    }
  }
  rule {
    name    = "db-exports"
    enabled = true
    filters {
      prefix_match = ["db-exports/"]
      blob_types   = ["blockBlob"]
    }
    actions {
      base_blob {
        tier_to_cool_after_days_since_modification_greater_than = 7
        delete_after_days_since_modification_greater_than       = 90
      }
    }
  }
}

resource "azurerm_private_endpoint" "blob" {
  name                = "pe-blob-${local.name}"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  subnet_id           = azurerm_subnet.private_endpoints.id
  private_service_connection {
    name                           = "blob"
    private_connection_resource_id = azurerm_storage_account.main.id
    subresource_names              = ["blob"]
    is_manual_connection           = false
  }
  tags = local.tags
}

resource "azurerm_role_assignment" "apps_blob" {
  scope                = azurerm_storage_account.main.id
  role_definition_name = "Storage Blob Data Contributor"
  principal_id         = azurerm_user_assigned_identity.apps.principal_id
}

# ---------- container apps: API and dashboard ----------

resource "azurerm_container_app_environment" "main" {
  name                           = "cae-${local.name}"
  location                       = azurerm_resource_group.main.location
  resource_group_name            = azurerm_resource_group.main.name
  log_analytics_workspace_id     = azurerm_log_analytics_workspace.main.id
  infrastructure_subnet_id       = azurerm_subnet.apps.id
  internal_load_balancer_enabled = false
  zone_redundancy_enabled        = true
  tags                           = local.tags
}

locals {
  api_secret_env = {
    DATABASE_URL          = "database-url"
    SESSION_SECRET        = "session-secret"
    ENCRYPTION_KEY        = "encryption-key"
    AGENT_SERVICE_TOKEN   = "agent-service-token"
    ANTHROPIC_API_KEY     = "anthropic-api-key"
    WHATSAPP_ACCESS_TOKEN = "whatsapp-access-token"
    WHATSAPP_APP_SECRET   = "whatsapp-app-secret"
    WHATSAPP_VERIFY_TOKEN = "whatsapp-verify-token"
    RESEND_API_KEY        = "resend-api-key"
    SAGE_ZA_API_KEY       = "sage-za-api-key"
    XERO_CLIENT_SECRET    = "xero-client-secret"
    PAYSTACK_SECRET_KEY   = "paystack-secret-key"
    YOCO_SECRET_KEY       = "yoco-secret-key"
    YOCO_WEBHOOK_SECRET   = "yoco-webhook-secret"
    SENTRY_DSN            = "sentry-dsn"
  }
}

resource "azurerm_container_app" "api" {
  name                         = "ca-${local.name}-api"
  container_app_environment_id = azurerm_container_app_environment.main.id
  resource_group_name          = azurerm_resource_group.main.name
  revision_mode                = "Single"
  identity {
    type         = "UserAssigned"
    identity_ids = [azurerm_user_assigned_identity.apps.id]
  }
  dynamic "secret" {
    for_each = local.api_secret_env
    content {
      name                = secret.value
      key_vault_secret_id = "${azurerm_key_vault.main.vault_uri}secrets/${secret.value}"
      identity            = azurerm_user_assigned_identity.apps.id
    }
  }
  ingress {
    external_enabled = true
    target_port      = 8080
    transport        = "http"
    traffic_weight {
      latest_revision = true
      percentage      = 100
    }
  }
  template {
    min_replicas = 2
    max_replicas = 6
    container {
      name   = "api"
      image  = var.api_image
      cpu    = 1
      memory = "2Gi"
      env {
        name  = "APP_ENV"
        value = var.environment
      }
      env {
        name  = "LOG_FORMAT"
        value = "json"
      }
      env {
        name  = "RECORDINGS_STORAGE"
        value = "azure"
      }
      dynamic "env" {
        for_each = local.api_secret_env
        content {
          name        = env.key
          secret_name = env.value
        }
      }
      liveness_probe {
        transport = "HTTP"
        port      = 8080
        path      = "/health"
      }
      readiness_probe {
        transport = "HTTP"
        port      = 8080
        path      = "/health"
      }
    }
  }
  tags = local.tags
}

resource "azurerm_container_app" "dashboard" {
  name                         = "ca-${local.name}-web"
  container_app_environment_id = azurerm_container_app_environment.main.id
  resource_group_name          = azurerm_resource_group.main.name
  revision_mode                = "Single"
  ingress {
    external_enabled = true
    target_port      = 3000
    transport        = "http"
    traffic_weight {
      latest_revision = true
      percentage      = 100
    }
  }
  template {
    min_replicas = 1
    max_replicas = 3
    container {
      name   = "web"
      image  = var.dashboard_image
      cpu    = 0.5
      memory = "1Gi"
      env {
        name  = "API_BASE_URL"
        value = "https://${azurerm_container_app.api.ingress[0].fqdn}"
      }
    }
  }
  tags = local.tags
}

# ---------- voice: LiveKit + SIP VM, and the Python agent VM ----------

resource "azurerm_network_security_group" "voice" {
  name                = "nsg-${local.name}-voice"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  tags                = local.tags

  security_rule {
    name                       = "https-and-turn"
    priority                   = 100
    direction                  = "Inbound"
    access                     = "Allow"
    protocol                   = "Tcp"
    source_port_range          = "*"
    destination_port_ranges    = ["443", "7881"]
    source_address_prefix      = "*"
    destination_address_prefix = "*"
  }
  security_rule {
    name                       = "webrtc-media"
    priority                   = 110
    direction                  = "Inbound"
    access                     = "Allow"
    protocol                   = "Udp"
    source_port_range          = "*"
    destination_port_range     = "50000-60000"
    source_address_prefix      = "*"
    destination_address_prefix = "*"
  }
  security_rule {
    name                       = "sip-from-trunk"
    priority                   = 120
    direction                  = "Inbound"
    access                     = "Allow"
    protocol                   = "*"
    source_port_range          = "*"
    destination_port_range     = "5060"
    source_address_prefix      = "Internet" # narrow to the SIP provider's IPs once chosen
    destination_address_prefix = "*"
  }
  dynamic "security_rule" {
    for_each = length(var.admin_ip_ranges) > 0 ? [1] : []
    content {
      name                       = "ssh-admin"
      priority                   = 200
      direction                  = "Inbound"
      access                     = "Allow"
      protocol                   = "Tcp"
      source_port_range          = "*"
      destination_port_range     = "22"
      source_address_prefixes    = var.admin_ip_ranges
      destination_address_prefix = "*"
    }
  }
}

resource "azurerm_subnet_network_security_group_association" "voice" {
  subnet_id                 = azurerm_subnet.voice.id
  network_security_group_id = azurerm_network_security_group.voice.id
}

locals {
  voice_vms = {
    livekit = { public = true }
    agent   = { public = false }
  }
}

resource "azurerm_public_ip" "livekit" {
  name                = "pip-${local.name}-livekit"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  allocation_method   = "Static"
  sku                 = "Standard"
  zones               = ["1"]
  tags                = local.tags
}

resource "azurerm_network_interface" "voice" {
  for_each            = local.voice_vms
  name                = "nic-${local.name}-${each.key}"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  ip_configuration {
    name                          = "primary"
    subnet_id                     = azurerm_subnet.voice.id
    private_ip_address_allocation = "Dynamic"
    public_ip_address_id          = each.value.public ? azurerm_public_ip.livekit.id : null
  }
  tags = local.tags
}

resource "azurerm_linux_virtual_machine" "voice" {
  for_each                        = local.voice_vms
  name                            = "vm-${local.name}-${each.key}"
  location                        = azurerm_resource_group.main.location
  resource_group_name             = azurerm_resource_group.main.name
  size                            = var.voice_vm_size
  zone                            = "1"
  admin_username                  = "voxen"
  disable_password_authentication = true
  network_interface_ids           = [azurerm_network_interface.voice[each.key].id]
  encryption_at_host_enabled      = true
  admin_ssh_key {
    username   = "voxen"
    public_key = var.ssh_public_key
  }
  identity {
    type         = "UserAssigned"
    identity_ids = [azurerm_user_assigned_identity.apps.id]
  }
  os_disk {
    caching              = "ReadWrite"
    storage_account_type = "Premium_LRS"
    disk_size_gb         = 64
  }
  source_image_reference {
    publisher = "Canonical"
    offer     = "ubuntu-24_04-lts"
    sku       = "server"
    version   = "latest"
  }
  custom_data = base64encode(file("${path.module}/cloud-init/${each.key}.yaml"))
  tags        = merge(local.tags, { role = each.key })
}

# ---------- alerts ----------

resource "azurerm_monitor_action_group" "oncall" {
  name                = "ag-${local.name}"
  resource_group_name = azurerm_resource_group.main.name
  short_name          = "voxen"
  email_receiver {
    name          = "founder"
    email_address = var.alert_email
  }
  tags = local.tags
}

resource "azurerm_application_insights_standard_web_test" "api_health" {
  name                    = "wt-${local.name}-health"
  location                = azurerm_resource_group.main.location
  resource_group_name     = azurerm_resource_group.main.name
  application_insights_id = azurerm_application_insights.main.id
  geo_locations           = ["emea-za-jnb-edge", "emea-nl-ams-azr"]
  frequency               = 300
  enabled                 = true
  request {
    url = "https://${azurerm_container_app.api.ingress[0].fqdn}/health"
  }
  validation_rules {
    expected_status_code = 200
  }
  tags = local.tags
}

resource "azurerm_application_insights" "main" {
  name                = "appi-${local.name}"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  workspace_id        = azurerm_log_analytics_workspace.main.id
  application_type    = "web"
  tags                = local.tags
}

resource "azurerm_monitor_metric_alert" "api_down" {
  name                = "alert-${local.name}-api-down"
  resource_group_name = azurerm_resource_group.main.name
  scopes              = [azurerm_application_insights_standard_web_test.api_health.id, azurerm_application_insights.main.id]
  description         = "The API health check failed from 2 locations."
  severity            = 1
  application_insights_web_test_location_availability_criteria {
    web_test_id           = azurerm_application_insights_standard_web_test.api_health.id
    component_id          = azurerm_application_insights.main.id
    failed_location_count = 2
  }
  action {
    action_group_id = azurerm_monitor_action_group.oncall.id
  }
  tags = local.tags
}
