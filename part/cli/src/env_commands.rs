use std::io::Write;
use std::path::Path;
use std::process::Command;

use tipple_config::EnvRecipes;

use crate::{EnvAction, EnvArgs, Output};

pub fn env_command(args: EnvArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let recipes = EnvRecipes::from_cwd(&cwd);
    for warning in &recipes.warnings {
        let _ = writeln!(std::io::stderr(), "warning: {warning}");
    }
    match args.action.unwrap_or(EnvAction::List) {
        EnvAction::List => {
            if recipes.is_empty() {
                return Output::ok(
                    "no environment recipes found (create .tippletree/env.md)".to_string(),
                );
            }
            Output::ok(format_list(&recipes))
        }
        EnvAction::Show { name } => match recipes.find(&name) {
            Some(recipe) => Output::ok(format_show(recipe)),
            None => Output::error(format!(
                "tipple env: unknown recipe `{name}` (available: {})",
                recipe_names(&recipes)
            )),
        },
        EnvAction::Run { name, dry_run } => match recipes.find(&name) {
            Some(recipe) => run_recipe(recipe, &cwd, dry_run),
            None => Output::error(format!(
                "tipple env: unknown recipe `{name}` (available: {})",
                recipe_names(&recipes)
            )),
        },
    }
}

fn recipe_names(recipes: &EnvRecipes) -> String {
    recipes
        .recipes
        .iter()
        .map(|recipe| recipe.name.clone())
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_list(recipes: &EnvRecipes) -> String {
    let source = recipes
        .path
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| ".tippletree/env.md".to_string());
    let mut out = format!("environment recipes from {source}:\n");
    for recipe in &recipes.recipes {
        out.push_str(&format!("  {}", recipe.name));
        if !recipe.description.is_empty() {
            out.push_str(&format!(" - {}", recipe.description));
        }
        if let Some(first) = recipe.commands.first() {
            let first_line = first.lines().next().unwrap_or("");
            out.push_str(&format!(": {first_line}"));
            let extra = (recipe.commands.len() - 1) + first.lines().count().saturating_sub(1);
            if extra > 0 {
                out.push_str(&format!(" (+{extra} more)"));
            }
        }
        out.push('\n');
    }
    out
}

fn format_show(recipe: &tipple_config::EnvRecipe) -> String {
    let mut out = format!("{}\n", recipe.name);
    if !recipe.description.is_empty() {
        out.push_str(&format!("{}\n", recipe.description));
    }
    for command in &recipe.commands {
        out.push_str(&format!("\n$ {command}\n"));
    }
    out
}

fn run_recipe(recipe: &tipple_config::EnvRecipe, cwd: &Path, dry_run: bool) -> Output {
    if dry_run {
        let mut out = format!("recipe {} (dry run):\n", recipe.name);
        for command in &recipe.commands {
            out.push_str(&format!("$ {command}\n"));
        }
        return Output::ok(out);
    }
    let mut stdout = String::new();
    let mut stderr = String::new();
    for (index, command) in recipe.commands.iter().enumerate() {
        stdout.push_str(&format!("$ {command}\n"));
        match Command::new("bash")
            .arg("-lc")
            .arg(command)
            .current_dir(cwd)
            .output()
        {
            Ok(output) => {
                stdout.push_str(&String::from_utf8_lossy(&output.stdout));
                stderr.push_str(&String::from_utf8_lossy(&output.stderr));
                if !output.status.success() {
                    let code = output.status.code().unwrap_or(1);
                    return Output {
                        stdout,
                        stderr: format!(
                            "{}tipple env: recipe `{}` failed at step {} with exit code {code}\n",
                            stderr,
                            recipe.name,
                            index + 1
                        ),
                        code,
                    };
                }
            }
            Err(err) => {
                return Output::error(format!(
                    "tipple env: recipe `{}` step {} could not start: {err}",
                    recipe.name,
                    index + 1
                ));
            }
        }
    }
    Output {
        stdout,
        stderr,
        code: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_config::{parse_env_recipes, EnvRecipes};

    fn sample() -> EnvRecipes {
        let mut recipes = parse_env_recipes(
            "## Setup\nInstall dependencies\n```sh\nnpm ci\n```\n\n## Test\n```sh\nnpm test\n```\n```sh\nnpm run lint\n```\n",
        );
        recipes.path = Some(std::path::PathBuf::from("/repo/.tippletree/env.md"));
        recipes
    }

    #[test]
    fn lists_and_shows_recipes() {
        let recipes = sample();
        let list = format_list(&recipes);
        assert!(list.contains("environment recipes from /repo/.tippletree/env.md"));
        assert!(list.contains("Setup - Install dependencies: npm ci"));
        assert!(list.contains("Test: npm test (+1 more)"));
        let shown = format_show(recipes.find("test").unwrap());
        assert!(shown.starts_with("Test\n"));
        assert!(shown.contains("$ npm test"));
        assert!(shown.contains("$ npm run lint"));
    }

    #[test]
    fn lists_multi_line_first_command_without_joining_operators() {
        let recipes =
            parse_env_recipes("## Dev\n```sh\ncargo run -p api &\npnpm --dir web dev\n```\n");
        let list = format_list(&recipes);
        assert!(list.contains(": cargo run -p api & (+1 more)"));
        assert!(!list.contains("&&"));
    }

    #[test]
    fn dry_run_prints_commands_without_running() {
        let recipes = sample();
        let recipe = recipes.find("test").unwrap();
        let output = run_recipe(recipe, Path::new("/nonexistent"), true);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("$ npm test"));
        assert!(output.stdout.contains("$ npm run lint"));
    }
}
