variable "subscription_id" {
  description = "Azure subscription to deploy into."
  type        = string
}

variable "environment" {
  description = "staging or production."
  type        = string
  default     = "production"
  validation {
    condition     = contains(["staging", "production"], var.environment)
    error_message = "environment must be staging or production."
  }
}

variable "location" {
  description = "Keep everything in South Africa (POPIA). Do not change without a reason."
  type        = string
  default     = "southafricanorth"
}

variable "admin_ip_ranges" {
  description = "Office/home IP ranges (CIDR) allowed to SSH to the voice VMs."
  type        = list(string)
  default     = []
}

variable "ssh_public_key" {
  description = "Public key for the voice VMs' admin user."
  type        = string
}

variable "api_image" {
  description = "Container image for the Rust API, e.g. ghcr.io/mad-titan1/voxen-api:sha."
  type        = string
}

variable "dashboard_image" {
  description = "Container image for the Next.js dashboard."
  type        = string
}

variable "postgres_sku" {
  type    = string
  default = "GP_Standard_D2ds_v5"
}

variable "voice_vm_size" {
  description = "Size for the LiveKit + SIP VM and the agent VM."
  type        = string
  default     = "Standard_D4as_v5"
}

variable "recording_retention_days" {
  description = "Safety net: the storage account deletes recordings older than this even if the app didn't."
  type        = number
  default     = 365
}

variable "alert_email" {
  description = "Where Azure sends availability alerts."
  type        = string
}
