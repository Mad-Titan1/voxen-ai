//! Prints the OpenAPI document, for generating the dashboard's TypeScript types.

use utoipa::OpenApi;

fn main() -> Result<(), serde_json::Error> {
    println!("{}", server::ApiDoc::openapi().to_pretty_json()?);
    Ok(())
}
