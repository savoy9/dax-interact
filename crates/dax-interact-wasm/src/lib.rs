use dax_interact_core::{self as engine, PreparedQueryRegistry};
use wasm_bindgen::prelude::*;

#[derive(Default)]
#[wasm_bindgen]
pub struct WasmEngine {
    plans: PreparedQueryRegistry,
}

#[wasm_bindgen]
impl WasmEngine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[wasm_bindgen(js_name = prepareQuery)]
    pub fn prepare_query(
        &self,
        dax: &str,
        config: Option<String>,
        schema: Option<String>,
    ) -> String {
        self.plans
            .prepare_query(Some(dax), config.as_deref(), schema.as_deref())
    }

    #[wasm_bindgen(js_name = rewritePrepared)]
    pub fn rewrite_prepared(&self, handle: i32, request: &str) -> String {
        self.plans.rewrite_prepared(handle, request)
    }

    #[wasm_bindgen(js_name = releaseQuery)]
    pub fn release_query(&self, handle: i32) -> bool {
        self.plans.release_query(handle)
    }

    pub fn rewrite(&self, dax: &str, request: &str, schema: Option<String>) -> String {
        engine::rewrite(dax, request, schema.as_deref())
    }

    #[wasm_bindgen(js_name = analyzeQuery)]
    pub fn analyze_query(
        &self,
        dax: &str,
        config: Option<String>,
        schema: Option<String>,
    ) -> String {
        engine::analyze_query(dax, config.as_deref(), schema.as_deref())
    }

    #[wasm_bindgen(js_name = suggestBindings)]
    pub fn suggest_bindings(
        &self,
        dax: &str,
        config: Option<String>,
        schema: Option<String>,
    ) -> String {
        engine::suggest_bindings(dax, config.as_deref(), schema.as_deref())
    }

    #[wasm_bindgen(js_name = buildSchemaFromInfoViews)]
    pub fn build_schema_from_info_views(
        &self,
        tables: &str,
        columns: &str,
        relationships: &str,
        measures: &str,
        case_sensitive: bool,
        collation: Option<String>,
    ) -> String {
        engine::build_schema_from_info_views(
            tables,
            columns,
            relationships,
            measures,
            case_sensitive,
            collation.as_deref(),
        )
    }
}
