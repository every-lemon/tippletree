use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-codemod-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("project")).unwrap();
    root
}

fn run_tipple(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("project"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("TIPPLETREE_DEMO")
        .env_remove("TIPPLETREE_OFFLINE")
        .output()
        .expect("run tipple")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn codemod_lists_builtin_recipes() {
    let root = temp_root("list");
    let output = run_tipple(&root, &["codemod", "list"]);
    let text = stdout(&output);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(text.contains("rename-identifier"), "recipes: {text}");
    assert!(text.contains("rename-macro"), "recipes: {text}");
    assert!(text.contains("rename-method"), "recipes: {text}");
    let json = run_tipple(&root, &["codemod", "list", "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert!(parsed.as_array().unwrap().len() >= 3);
}

#[test]
fn codemod_dry_run_shows_diff_and_apply_writes_files() {
    let root = temp_root("rename");
    let project = root.join("project");
    let file = project.join("lib.rs");
    fs::write(
        &file,
        "fn old_api(value: u32) -> u32 {\n    old_api(value)\n}\n",
    )
    .unwrap();
    let dry = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-identifier",
            "--arg",
            "from=old_api",
            "--arg",
            "to=new_api",
        ],
    );
    assert!(dry.status.success(), "stderr: {}", stderr(&dry));
    let text = stdout(&dry);
    assert!(text.contains("--- a/lib.rs"), "diff missing: {text}");
    assert!(text.contains("-fn old_api"), "removed line missing: {text}");
    assert!(text.contains("+fn new_api"), "added line missing: {text}");
    assert!(text.contains("2 change(s) in 1 file(s)"), "summary: {text}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "fn old_api(value: u32) -> u32 {\n    old_api(value)\n}\n"
    );

    let applied = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-identifier",
            "--arg",
            "from=old_api",
            "--arg",
            "to=new_api",
            "--apply",
        ],
    );
    assert!(applied.status.success(), "stderr: {}", stderr(&applied));
    assert!(stdout(&applied).contains("2 change(s) in 1 file(s)"));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "fn new_api(value: u32) -> u32 {\n    new_api(value)\n}\n"
    );
}

#[test]
fn codemod_recipes_cover_macros_and_methods_across_languages() {
    let root = temp_root("macros");
    let project = root.join("project");
    fs::write(
        project.join("main.rs"),
        "fn main() {\n    todo!();\n    std::todo!();\n    let _ = vec![todo!(); 2];\n}\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-macro",
            "--arg",
            "from=todo",
            "--arg",
            "to=unimplemented",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("main.rs")).unwrap(),
        "fn main() {\n    unimplemented!();\n    std::unimplemented!();\n    let _ = vec![unimplemented!(); 2];\n}\n"
    );

    let root = temp_root("methods");
    let project = root.join("project");
    fs::write(project.join("app.py"), "result = obj.old_run(1)\n").unwrap();
    fs::write(
        project.join("app.rs"),
        "fn call(obj: &Thing) {\n    obj.old_run(1);\n    obj.old_run::<u32>(1);\n}\n",
    )
    .unwrap();
    fs::write(project.join("app.ts"), "const x = obj.oldRun(1);\n").unwrap();
    fs::write(
        project.join("app.go"),
        "package main\nfunc f() { obj.OldRun(1) }\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-method",
            "--arg",
            "from=old_run",
            "--arg",
            "to=new_run",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("app.py")).unwrap(),
        "result = obj.new_run(1)\n"
    );
    assert_eq!(
        fs::read_to_string(project.join("app.rs")).unwrap(),
        "fn call(obj: &Thing) {\n    obj.new_run(1);\n    obj.new_run::<u32>(1);\n}\n"
    );

    let json = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-method",
            "--arg",
            "from=oldRun",
            "--arg",
            "to=newRun",
            "--json",
        ],
    );
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(parsed["recipe"], "rename-method");
    assert_eq!(parsed["applied"], false);
    assert_eq!(parsed["files"], 1);
    assert!(stdout(&json).contains("newRun"));
}

#[test]
fn codemod_reports_missing_arguments_and_unknown_recipes() {
    let root = temp_root("errors");
    let missing = run_tipple(&root, &["codemod", "run", "rename-identifier"]);
    assert!(!missing.status.success());
    assert!(stderr(&missing).contains("requires --arg from=<value>"));
    let unknown = run_tipple(
        &root,
        &["codemod", "run", "nope", "--arg", "from=a", "--arg", "to=b"],
    );
    assert!(!unknown.status.success());
    assert!(stderr(&unknown).contains("unknown recipe"));
}

#[test]
fn codemod_leaves_strings_comments_and_prose_untouched() {
    let root = temp_root("strings");
    let project = root.join("project");
    fs::write(
        project.join("lib.rs"),
        "// old_api stays in comments\nconst NAME: &str = \"old_api\";\nfn old_api() {}\nfn call() {\n    let text = \"old_api()\";\n    old_api();\n}\n",
    )
    .unwrap();
    fs::write(
        project.join("notes.py"),
        "# old_api in a comment\nlabel = 'old_api'\ndef old_api():\n    return 'old_api'\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-identifier",
            "--arg",
            "from=old_api",
            "--arg",
            "to=new_api",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("lib.rs")).unwrap(),
        "// old_api stays in comments\nconst NAME: &str = \"old_api\";\nfn new_api() {}\nfn call() {\n    let text = \"old_api()\";\n    new_api();\n}\n"
    );
    assert_eq!(
        fs::read_to_string(project.join("notes.py")).unwrap(),
        "# old_api in a comment\nlabel = 'old_api'\ndef new_api():\n    return 'old_api'\n"
    );
}

#[test]
fn codemod_renames_go_struct_fields_and_selectors() {
    let root = temp_root("go-fields");
    let project = root.join("project");
    fs::write(
        project.join("user.go"),
        "package main\n\ntype User struct {\n\told_field int\n}\n\nfunc f(u User) int {\n\t_ = User{old_field: 1}\n\treturn u.old_field\n}\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-identifier",
            "--arg",
            "from=old_field",
            "--arg",
            "to=new_field",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("user.go")).unwrap(),
        "package main\n\ntype User struct {\n\tnew_field int\n}\n\nfunc f(u User) int {\n\t_ = User{new_field: 1}\n\treturn u.new_field\n}\n"
    );
}

#[test]
fn codemod_renames_typescript_properties_and_shorthand() {
    let root = temp_root("ts-properties");
    let project = root.join("project");
    fs::write(
        project.join("shape.ts"),
        "class C {\n    old_api() {}\n}\nconst obj = { old_api: 1 };\nconst bare = obj.old_api;\nconst shorthand = { old_api };\nconst { old_api } = obj;\ninterface Shape {\n    old_api: string;\n}\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-identifier",
            "--arg",
            "from=old_api",
            "--arg",
            "to=new_api",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("shape.ts")).unwrap(),
        "class C {\n    new_api() {}\n}\nconst obj = { new_api: 1 };\nconst bare = obj.new_api;\nconst shorthand = { new_api };\nconst { new_api } = obj;\ninterface Shape {\n    new_api: string;\n}\n"
    );
}

#[test]
fn codemod_renames_go_type_names() {
    let root = temp_root("go-types");
    let project = root.join("project");
    fs::write(
        project.join("user.go"),
        "package main\n\ntype old_user struct{}\n\nfunc makeUser() old_user {\n\treturn old_user{}\n}\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-identifier",
            "--arg",
            "from=old_user",
            "--arg",
            "to=new_user",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("user.go")).unwrap(),
        "package main\n\ntype new_user struct{}\n\nfunc makeUser() new_user {\n\treturn new_user{}\n}\n"
    );
}

#[test]
fn codemod_renames_rust_type_and_field_names() {
    let root = temp_root("rust-types");
    let project = root.join("project");
    fs::write(
        project.join("lib.rs"),
        "struct old_user {\n    old_name: String,\n}\n\nfn load(u: &old_user) -> String {\n    u.old_name.clone()\n}\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-identifier",
            "--arg",
            "from=old_name",
            "--arg",
            "to=new_name",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("lib.rs")).unwrap(),
        "struct old_user {\n    new_name: String,\n}\n\nfn load(u: &old_user) -> String {\n    u.new_name.clone()\n}\n"
    );
    let root2 = temp_root("rust-types2");
    let project2 = root2.join("project");
    fs::write(
        project2.join("lib.rs"),
        "struct old_user {\n    name: String,\n}\n\nfn load(u: &old_user) -> String {\n    u.name.clone()\n}\n",
    )
    .unwrap();
    let output = run_tipple(
        &root2,
        &[
            "codemod",
            "run",
            "rename-identifier",
            "--arg",
            "from=old_user",
            "--arg",
            "to=new_user",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project2.join("lib.rs")).unwrap(),
        "struct new_user {\n    name: String,\n}\n\nfn load(u: &new_user) -> String {\n    u.name.clone()\n}\n"
    );
}

#[test]
fn codemod_renames_typescript_method_definitions_with_calls() {
    let root = temp_root("ts-method-defs");
    let project = root.join("project");
    fs::write(
        project.join("service.ts"),
        "interface Api {\n    old_run(): void;\n}\nabstract class Base {\n    abstract old_run(): void;\n}\nclass Service implements Api {\n    old_run() {}\n}\nconst service = new Service();\nservice.old_run();\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-method",
            "--arg",
            "from=old_run",
            "--arg",
            "to=new_run",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("service.ts")).unwrap(),
        "interface Api {\n    new_run(): void;\n}\nabstract class Base {\n    abstract new_run(): void;\n}\nclass Service implements Api {\n    new_run() {}\n}\nconst service = new Service();\nservice.new_run();\n"
    );
}

#[test]
fn codemod_renames_python_method_definitions_with_calls() {
    let root = temp_root("py-method-defs");
    let project = root.join("project");
    fs::write(
        project.join("service.py"),
        "class Service:\n    def old_run(self):\n        pass\n\ndef helper():\n    pass\n\nservice = Service()\nservice.old_run()\n",
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "codemod",
            "run",
            "rename-method",
            "--arg",
            "from=old_run",
            "--arg",
            "to=new_run",
            "--apply",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        fs::read_to_string(project.join("service.py")).unwrap(),
        "class Service:\n    def new_run(self):\n        pass\n\ndef helper():\n    pass\n\nservice = Service()\nservice.new_run()\n"
    );
}
