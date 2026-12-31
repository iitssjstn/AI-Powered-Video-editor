//! Route table. Each entry registers the handler, the permission it needs and its
//! documentation, so the OpenAPI description cannot drift from what the server does.

use crate::App;
use axum::extract::Extension;
use axum::routing::MethodRouter;
use axum::Router;
use schemars::{gen::SchemaSettings, JsonSchema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// No login needed.
    Public,
    Read,
    Write,
    Render,
    Ai,
    Admin,
}

/// Marker for "no body".
#[derive(JsonSchema)]
pub struct Empty {}
/// Marker for binary responses and multipart uploads.
#[derive(JsonSchema)]
pub struct Binary {}

pub struct Api {
    router: Router<App>,
    paths: Map<String, Value>,
    gen: SchemaGenerator,
}

impl Default for Api {
    fn default() -> Self {
        let gen = SchemaSettings::openapi3().into_generator();
        Self { router: Router::new(), paths: Map::new(), gen }
    }
}

impl Api {
    fn body<T: JsonSchema>(&mut self) -> Option<Value> {
        match T::schema_name().as_str() {
            "Empty" => None,
            "Binary" => {
                Some(json!({"application/octet-stream":{"schema":{"type":"string","format":"binary"}}}))
            }
            _ => Some(json!({"application/json":{"schema": self.gen.subschema_for::<T>()}})),
        }
    }

    /// `B` is the request body, `R` the response. `query` lists optional query parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn add<B: JsonSchema, R: JsonSchema>(
        mut self,
        method: &str,
        path: &str,
        scope: Scope,
        tag: &str,
        summary: &str,
        query: &[&str],
        handler: MethodRouter<App>,
    ) -> Self {
        let mut params: Vec<Value> = path
            .split('/')
            .filter_map(|p| p.strip_prefix('{')?.strip_suffix('}'))
            .map(|p| json!({"name":p,"in":"path","required":true,"schema":{"type":"string"}}))
            .collect();
        params.extend(query.iter().map(|q| json!({"name":q,"in":"query","schema":{"type":"string"}})));
        let mut op = json!({"tags":[tag],"summary":summary,"parameters":params});
        if let Some(b) = self.body::<B>() {
            let b = if path.ends_with("/upload") {
                json!({"multipart/form-data":{"schema":{"type":"object","properties":{"file":{"type":"string","format":"binary"}}}}})
            } else {
                b
            };
            op["requestBody"] = json!({"required":true,"content":b});
        }
        let mut ok = json!({"description":"OK"});
        if let Some(r) = self.body::<R>() {
            ok["content"] = r;
        }
        op["responses"] = json!({"200":ok,"default":{"description":"Error","content":{"application/json":{"schema":{"$ref":"#/components/schemas/Error"}}}}});
        if scope != Scope::Public {
            let s = json!(scope);
            op["security"] = json!([{"apiKey":[]},{"session":[]}]);
            op["description"] = json!(format!("Vereist recht: `{}`.", s.as_str().unwrap_or("")));
        }
        self.paths.entry(format!("/api/v1{path}")).or_insert_with(|| json!({}))[method] = op;
        self.router = self.router.route(path, handler.route_layer(Extension(scope)));
        self
    }

    pub fn build(mut self) -> (Router<App>, Value) {
        let mut schemas = Map::new();
        for (k, v) in self.gen.take_definitions() {
            schemas.insert(k, json!(v));
        }
        schemas.insert(
            "Error".into(),
            json!({"type":"object","properties":{"error":{"type":"object","properties":{
            "status":{"type":"integer"},"message":{"type":"string"}}}}}),
        );
        let doc = json!({
            "openapi": "3.0.3",
            "info": {"title":"Cutline API","version":env!("CARGO_PKG_VERSION"),
                "description":"Stuur projecten, media, AI-opdrachten en renders aan. Authenticatie: `Authorization: Bearer <API-key>`. Binnen /api/v1 worden alleen velden toegevoegd; wijzigingen die bestaande aanroepen breken krijgen een nieuw versienummer."},
            "paths": self.paths,
            "components": {"schemas": schemas, "securitySchemes": {
                "apiKey":{"type":"http","scheme":"bearer"},
                "session":{"type":"apiKey","in":"cookie","name":"cutline_session"}}},
        });
        (self.router, doc)
    }
}
