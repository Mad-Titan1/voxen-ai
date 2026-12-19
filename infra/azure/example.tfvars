# Copy to production.tfvars (git-ignored) and fill in. No secrets go here.
subscription_id = "00000000-0000-0000-0000-000000000000"
environment     = "production"
ssh_public_key  = "ssh-ed25519 AAAA... you@laptop"
admin_ip_ranges = ["198.51.100.10/32"]
api_image       = "ghcr.io/mad-titan1/voxen-api:latest"
dashboard_image = "ghcr.io/mad-titan1/voxen-dashboard:latest"
alert_email     = "you@example.com"
