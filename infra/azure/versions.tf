# Voxen on Azure South Africa North (Johannesburg).
# WRITTEN BUT NOT APPLIED. Nothing here runs until Naushad says so (see README.md).

terraform {
  required_version = ">= 1.9"
  required_providers {
    azurerm = {
      source  = "hashicorp/azurerm"
      version = "~> 4.81"
    }
    random = {
      source  = "hashicorp/random"
      version = "~> 3.9"
    }
  }
  # State lives in a separate storage account created by hand once (README step 2),
  # so this file never holds secrets. Pass the details with -backend-config.
  backend "azurerm" {}
}

provider "azurerm" {
  features {
    key_vault {
      purge_soft_delete_on_destroy = false
    }
    resource_group {
      prevent_deletion_if_contains_resources = true
    }
  }
  subscription_id = var.subscription_id
}
