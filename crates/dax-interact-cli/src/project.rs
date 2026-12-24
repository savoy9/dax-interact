use dax_interact_core::{ProjectQuery, resolve_project};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
};

const CONFIG: &str = "dax-interact.config.json";

#[derive(Default)]
struct Inventory {
    queries: Vec<String>,
    snapshots: BTreeMap<String, Option<String>>,
    catalogs: Vec<String>,
}

impl Inventory {
    // Unlike check, initialization must not follow links out of the project.
    fn scan(&mut self, root: &Path, dir: &Path, in_models: bool) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            let name = if cfg!(windows) {
                entry.file_name().to_string_lossy().to_ascii_lowercase()
            } else {
                entry.file_name().to_string_lossy().into_owned()
            };
            if kind.is_dir() {
                if !matches!(name.as_str(), ".git" | "node_modules" | "dist" | "target") {
                    self.scan(root, &path, in_models || name == "models")?;
                }
            } else if kind.is_file() {
                let file = relative(root, &path);
                if name.ends_with(".dax") && name != ".dax" {
                    self.queries.push(file);
                } else if name == "model.sqlite" {
                    self.catalogs.push(file);
                } else if name == "schema.json"
                    || name.ends_with("-schema.json")
                    || name.ends_with(".schema.json")
                    || in_models && name.ends_with(".json")
                {
                    let bytes = fs::read(path)?;
                    self.snapshots.insert(file, String::from_utf8(bytes).ok());
                }
            }
        }
        Ok(())
    }
}

pub fn init(mut args: impl Iterator<Item = String>) -> Result<u8, String> {
    let force = match args.next().as_deref() {
        None => false,
        Some("--force") if args.next().is_none() => true,
        _ => return Err("Usage: dax-interact init [--force]".into()),
    };
    let config = Path::new(CONFIG);
    match fs::symlink_metadata(config) {
        Ok(meta) if !meta.is_file() => return Err(format!("{CONFIG} is not a regular file.")),
        Ok(_) if !force => {
            return Err(format!(
                "{CONFIG} already exists. Use --force to replace it."
            ));
        }
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(format!("{CONFIG}: {e}")),
        _ => {}
    }
    let root = env::current_dir().map_err(|e| e.to_string())?;
    let mut files = Inventory::default();
    files
        .scan(&root, &root, false)
        .map_err(|e| format!("{}: {e}", root.display()))?;
    let (contents, report) = dax_interact_core::init_project(
        files.queries,
        files.snapshots,
        files.catalogs,
        cfg!(windows),
    )?;
    if force {
        super::schema::publish(config, &contents)
    } else {
        fs::File::create_new(config).and_then(|mut file| file.write_all(contents.as_bytes()))
    }
    .map_err(|e| format!("{CONFIG}: {e}"))?;
    println!("{report}");
    Ok(0)
}

fn discover(cwd: &Path) -> Result<Option<PathBuf>, String> {
    for dir in cwd.ancestors() {
        let file = dir.join(CONFIG);
        match fs::symlink_metadata(&file) {
            Ok(_) => return Ok(Some(file)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
    }
    Ok(None)
}

fn collect_queries(
    dir: &Path,
    paths: &mut Vec<String>,
    ancestors: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    // Preserve each visible alias, but never follow a link back into its own ancestry.
    let target = dir.canonicalize()?;
    if ancestors.contains(&target) {
        return Ok(());
    }
    ancestors.push(target);
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_queries(&path, paths, ancestors)?;
        } else if path.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext == "dax" || cfg!(windows) && ext.eq_ignore_ascii_case("dax"))
        {
            paths.push(path.to_string_lossy().into_owned());
        }
    }
    ancestors.pop();
    Ok(())
}

fn inventory(dir: &Path) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    collect_queries(dir, &mut paths, &mut Vec::new())
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    paths.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    Ok(paths)
}

pub fn query_paths(path: &str, has_config: bool) -> Result<Vec<String>, String> {
    if !Path::new(path).is_dir() {
        return Ok(vec![path.to_owned()]);
    }
    if has_config {
        return Err("--config applies to a single query file, not a directory.".into());
    }
    let paths = inventory(Path::new(path))?;
    if paths.is_empty() {
        return Err("No .dax files found.".into());
    }
    Ok(paths)
}

// Normalize `..` without resolving symlinks: selectors match visible paths.
fn absolute(base: &Path, path: &str) -> PathBuf {
    let mut result = PathBuf::new();
    for part in base.join(path).components() {
        if part == Component::ParentDir {
            result.pop();
        } else {
            result.push(part);
        }
    }
    result
}

fn below<'a>(root: &Path, path: &'a Path) -> Option<&'a Path> {
    if !cfg!(windows) {
        return path.strip_prefix(root).ok();
    }
    // Match Node's Windows path.relative without resolving visible aliases.
    let mut parts = path.components();
    for part in root.components() {
        let actual = parts.next()?.as_os_str();
        let expected = part.as_os_str();
        if !actual.eq_ignore_ascii_case(expected)
            && actual.to_str()?.to_lowercase() != expected.to_str()?.to_lowercase()
        {
            return None;
        }
    }
    Some(parts.as_path())
}

fn relative(root: &Path, path: &Path) -> String {
    let name = below(root, path).unwrap_or(path).to_string_lossy();
    if cfg!(windows) {
        name.replace('\\', "/")
    } else {
        name.into_owned()
    }
}

pub fn queries(path: Option<&str>, has_config: bool) -> Result<Vec<ProjectQuery>, String> {
    let cwd = env::current_dir().map_err(|e| e.to_string())?;
    let file = path.filter(|p| !Path::new(p).is_dir());
    if has_config && file.is_none() {
        return Err("--config applies to a single query file, not a directory.".into());
    }
    let result: Vec<_> = if let Some(config) = discover(&cwd)? {
        let root = config.parent().unwrap();
        let raw = super::read(&config.to_string_lossy())?;
        let paths = if let Some(file) = file {
            vec![relative(root, &absolute(&cwd, file))]
        } else {
            inventory(root)?
                .iter()
                .map(|p| relative(root, Path::new(p)))
                .collect()
        };
        let queries = resolve_project(&raw, &paths, file.is_some(), cfg!(windows))
            .map_err(|e| format!("{}: {e}", config.display()))?;
        let dir = path
            .map(|p| absolute(&cwd, p))
            .unwrap_or_else(|| root.to_owned());
        queries
            .into_iter()
            .filter_map(|mut q| {
                let full = absolute(root, &q.path);
                q.path = match (file, path) {
                    (Some(file), _) => file.to_owned(),
                    (None, Some(folder)) => Path::new(folder)
                        .join(below(&dir, &full)?)
                        .to_string_lossy()
                        .into_owned(),
                    _ => full.to_string_lossy().into_owned(),
                };
                q.schema = q
                    .schema
                    .map(|s| absolute(root, &s).to_string_lossy().into_owned());
                Some(q)
            })
            .collect()
    } else {
        let path =
            path.ok_or_else(|| format!("No {CONFIG} found. Supply a query file or directory."))?;
        query_paths(path, has_config)?
            .into_iter()
            .map(|path| ProjectQuery {
                path,
                schema: None,
                strict: false,
                config: None,
            })
            .collect()
    };
    if result.is_empty() {
        return Err("No .dax files found.".into());
    }
    Ok(result)
}
