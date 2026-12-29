use dax_interact_core::{self as engine, PreparedQueryRegistry};
use serde_json::{json, value::RawValue};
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

    #[wasm_bindgen(js_name = cliInitProject)]
    pub fn cli_init_project(
        &self,
        queries: Vec<String>,
        snapshots: &str,
        catalogs: Vec<String>,
        windows: bool,
    ) -> Result<String, JsError> {
        let starter =
            engine::init_project(queries, serde_json::from_str(snapshots)?, catalogs, windows)
                .map_err(|e| JsError::new(&e))?;
        Ok(serde_json::to_string(&starter)?)
    }

    #[wasm_bindgen(js_name = resolveProject)]
    pub fn resolve_project(
        &self,
        raw: &str,
        paths: Vec<String>,
        explicit_file: bool,
        windows: bool,
    ) -> Result<String, JsError> {
        let queries = engine::resolve_project(raw, &paths, explicit_file, windows)
            .map_err(|e| JsError::new(&e))?;
        Ok(serde_json::to_string(&queries)?)
    }

    // Keep nested JSON raw until Core validates it, including overwritten duplicate values.
    #[wasm_bindgen(js_name = cliRequest)]
    pub fn cli_request(
        &self,
        raw: &str,
        config: Option<String>,
        prepared: bool,
    ) -> Result<String, JsError> {
        let mut fields = engine::request_fields(raw).map_err(|e| JsError::new(&e))?;
        let embedded = fields.remove("config").filter(|v| v.get() != "null");
        let config = match (config, embedded) {
            (Some(_), Some(_)) => return Err(JsError::new("Supply config only once.")),
            (Some(raw), None) => Some(
                serde_json::from_str::<Option<Box<RawValue>>>(&raw)?
                    .ok_or_else(|| JsError::new("Expected a non-null config."))?,
            ),
            (None, embedded) => embedded,
        };
        if prepared {
            return Ok(json!({
                "request": serde_json::to_string(&fields)?,
                "config": config.as_deref().map(RawValue::get),
            })
            .to_string());
        }
        if let Some(config) = config {
            fields.insert("config".into(), config);
        }
        Ok(serde_json::to_string(&fields)?)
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

    #[wasm_bindgen(js_name = reachesQuery)]
    pub fn reaches_query(
        &self,
        handle: i32,
        sources: Vec<String>,
        highlights: &str,
    ) -> Result<Option<bool>, JsError> {
        let outputs: Vec<_> = serde_json::from_str(highlights)?;
        self.plans
            .reaches_query(handle, &sources, &outputs)
            .map_err(JsError::new)
    }

    #[wasm_bindgen(js_name = releaseQuery)]
    pub fn release_query(&self, handle: i32) -> bool {
        self.plans.release_query(handle)
    }

    pub fn rewrite(&self, dax: &str, request: &str, schema: Option<String>) -> String {
        engine::rewrite(dax, request, schema.as_deref())
    }

    #[wasm_bindgen(js_name = buildSlicerQuery)]
    pub fn build_slicer_query(&self, options: &str, schema: Option<String>) -> String {
        engine::build_slicer_query(options, schema.as_deref())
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

    #[wasm_bindgen(js_name = buildSchemaSnapshot)]
    pub fn build_schema_snapshot(
        &self,
        tables: &str,
        columns: &str,
        relationships: &str,
        measures: &str,
        case_sensitive: bool,
        collation: Option<String>,
    ) -> String {
        engine::build_schema_snapshot(
            [tables, columns, relationships, measures],
            case_sensitive,
            collation.as_deref(),
        )
    }

    #[wasm_bindgen(js_name = cliDiffSchema)]
    pub fn cli_diff_schema(
        &self,
        old: &str,
        new: &str,
        queries: &str,
        config: Option<String>,
        strict: bool,
        json: bool,
    ) -> Result<String, JsError> {
        let result = engine::diff_schema(
            old,
            new,
            serde_json::from_str(queries)?,
            config.as_deref(),
            strict,
            json,
        )
        .map_err(|e| JsError::new(&e))?;
        Ok(serde_json::to_string(&result)?)
    }

    #[wasm_bindgen(js_name = cliImportSchema)]
    pub fn cli_import_schema(
        &self,
        tables: &str,
        columns: &str,
        relationships: &str,
        measures: &str,
        case_sensitive: bool,
    ) -> Result<String, JsError> {
        engine::import_schema(tables, columns, relationships, measures, case_sensitive)
            .map_err(|e| JsError::new(&e))
    }
}
