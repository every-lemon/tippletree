use std::fs;
use std::path::{Path, PathBuf};

pub const ENV_RECIPE_DIR: &str = ".tippletree";
pub const ENV_RECIPE_FILE: &str = "env.md";
pub const MAX_RECIPES: usize = 32;
pub const MAX_DESCRIPTION_CHARS: usize = 240;
pub const MAX_COMMAND_CHARS: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvRecipe {
    pub name: String,
    pub description: String,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvRecipes {
    pub path: Option<PathBuf>,
    pub recipes: Vec<EnvRecipe>,
    pub warnings: Vec<String>,
}

impl EnvRecipes {
    pub fn from_cwd(cwd: &Path) -> Self {
        let Some(path) = find_env_file(cwd) else {
            return Self::default();
        };
        match fs::read_to_string(&path) {
            Ok(content) => {
                let mut parsed = parse_env_recipes(&content);
                parsed.path = Some(path);
                parsed
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => Self {
                path: Some(path.clone()),
                recipes: Vec::new(),
                warnings: vec![format!("failed to read {}: {err}", path.display())],
            },
        }
    }

    pub fn is_empty(&self) -> bool {
        self.recipes.is_empty()
    }

    pub fn find(&self, name: &str) -> Option<&EnvRecipe> {
        let wanted = name.trim().to_ascii_lowercase();
        self.recipes
            .iter()
            .find(|recipe| recipe.name.to_ascii_lowercase() == wanted)
    }

    pub fn prompt(&self) -> String {
        if self.recipes.is_empty() {
            return String::new();
        }
        let mut lines = Vec::new();
        let source = self
            .path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| ENV_RECIPE_FILE.to_string());
        lines.push(format!("Environment recipes from {source}:"));
        for recipe in &self.recipes {
            let mut line = format!("- {}:", recipe.name);
            if !recipe.description.is_empty() {
                line.push(' ');
                line.push_str(&recipe.description);
            }
            let preview = recipe
                .commands
                .first()
                .map(|command| command.replace('\n', " && "))
                .unwrap_or_default();
            if !preview.is_empty() {
                line.push_str(&format!(" `{preview}`"));
            }
            if recipe.commands.len() > 1 {
                line.push_str(&format!(" ({} steps)", recipe.commands.len()));
            }
            lines.push(line);
        }
        lines.join("\n")
    }
}

fn find_env_file(cwd: &Path) -> Option<PathBuf> {
    for ancestor in cwd.ancestors() {
        let candidate = ancestor.join(ENV_RECIPE_DIR).join(ENV_RECIPE_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn parse_env_recipes(content: &str) -> EnvRecipes {
    let mut recipes: Vec<EnvRecipe> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut current: Option<EnvRecipe> = None;
    let mut description_lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut fence_lines: Vec<String> = Vec::new();
    let mut fence_start: Option<usize> = None;

    for (index, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            if in_fence {
                in_fence = false;
                fence_start = None;
                let command = fence_lines.join("\n").trim().to_string();
                fence_lines.clear();
                if !command.is_empty() {
                    if let Some(recipe) = current.as_mut() {
                        if command.chars().count() <= MAX_COMMAND_CHARS {
                            recipe.commands.push(command);
                        } else {
                            warnings.push(format!(
                                "recipe `{}` command is too long and was skipped",
                                recipe.name
                            ));
                        }
                    }
                }
            } else {
                in_fence = true;
                fence_start = Some(index + 1);
                fence_lines.clear();
            }
            continue;
        }
        if in_fence {
            fence_lines.push(line.to_string());
            continue;
        }
        if trimmed.starts_with("## ") {
            if let Some(recipe) = current.take() {
                if !recipe.commands.is_empty() {
                    if recipes.len() >= MAX_RECIPES {
                        warnings.push(format!(
                            "more than {MAX_RECIPES} recipes; extra sections were skipped"
                        ));
                        break;
                    }
                    recipes.push(finish_recipe(recipe, &mut description_lines));
                }
            }
            description_lines.clear();
            let name = trimmed.trim_start_matches('#').trim().to_string();
            current = Some(EnvRecipe {
                name,
                description: String::new(),
                commands: Vec::new(),
            });
            continue;
        }
        if current.is_some() && !trimmed.is_empty() && !trimmed.starts_with('#') {
            description_lines.push(trimmed.to_string());
        }
    }
    if in_fence {
        warnings.push(format!(
            "unterminated code fence starting at line {}",
            fence_start.unwrap_or(1)
        ));
    }
    if let Some(recipe) = current.take() {
        if !recipe.commands.is_empty() && recipes.len() < MAX_RECIPES {
            recipes.push(finish_recipe(recipe, &mut description_lines));
        }
    }
    EnvRecipes {
        path: None,
        recipes,
        warnings,
    }
}

fn finish_recipe(mut recipe: EnvRecipe, description_lines: &mut Vec<String>) -> EnvRecipe {
    let description = description_lines.join(" ").trim().to_string();
    recipe.description = description.chars().take(MAX_DESCRIPTION_CHARS).collect();
    recipe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_descriptions_and_code_blocks() {
        let content = "# Environment\n\nIntro text\n\n## Setup\nInstall dependencies before building.\n\n```sh\nnpm ci\n```\n\n## Test\n```sh\nnpm test\n```\n\n```sh\nnpm run lint\n```\n\n## Empty\nNo commands here.\n";
        let parsed = parse_env_recipes(content);
        assert_eq!(parsed.recipes.len(), 2);
        assert_eq!(parsed.recipes[0].name, "Setup");
        assert_eq!(
            parsed.recipes[0].description,
            "Install dependencies before building."
        );
        assert_eq!(parsed.recipes[0].commands, vec!["npm ci".to_string()]);
        assert_eq!(parsed.recipes[1].name, "Test");
        assert_eq!(
            parsed.recipes[1].commands,
            vec!["npm test".to_string(), "npm run lint".to_string()]
        );
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn reports_unterminated_code_fence() {
        let parsed = parse_env_recipes("## Setup\n```sh\nnpm ci\n");
        assert!(parsed.recipes.is_empty());
        assert!(parsed.warnings[0].contains("unterminated code fence"));
    }

    #[test]
    fn loads_nearest_env_file_and_builds_prompt() {
        let root = std::env::temp_dir().join(format!("tipple-env-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let nested = root.join("repo").join("crates").join("app");
        fs::create_dir_all(nested.join(ENV_RECIPE_DIR)).unwrap();
        fs::create_dir_all(root.join("repo").join(ENV_RECIPE_DIR)).unwrap();
        fs::write(
            root.join("repo").join(ENV_RECIPE_DIR).join(ENV_RECIPE_FILE),
            "## Test\nRun the suite\n```sh\ncargo test\n```\n",
        )
        .unwrap();
        fs::write(
            nested.join(ENV_RECIPE_DIR).join(ENV_RECIPE_FILE),
            "## Build\n```sh\ncargo build\n```\n",
        )
        .unwrap();
        let loaded = EnvRecipes::from_cwd(&nested);
        assert_eq!(loaded.recipes.len(), 1);
        assert_eq!(loaded.recipes[0].name, "Build");
        let prompt = loaded.prompt();
        assert!(prompt.contains("Environment recipes from"));
        assert!(prompt.contains("- Build: `cargo build`"));
        assert!(loaded.find("build").is_some());
        assert!(loaded.find("missing").is_none());
        let _ = fs::remove_dir_all(&root);
    }
}
