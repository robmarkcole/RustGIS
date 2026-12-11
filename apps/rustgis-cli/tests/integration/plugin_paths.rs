//! A process plugin's folder and `save` parameters take plain paths on the command line (#3382).

// The plugin is a shell script.
#![cfg(unix)]

use crate::{TempDir, command};

#[test]
fn a_plugin_tool_takes_a_folder_and_a_new_file_as_paths() {
    let dir = TempDir::new("plugin-paths");
    let plugin = dir.0.join("conv");
    std::fs::create_dir_all(dir.0.join("models")).unwrap();
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(
        plugin.join("plugin.json"),
        r#"{"id": "conv", "name": "Conv", "version": "1.0.0", "description": "test", "runtime": "process",
            "run": ["sh", "run.sh"], "permissions": ["files"], "tools": [{"id": "c", "name": "Convert", "params": [
            {"name": "input", "label": "Input", "kind": "layer"},
            {"name": "models", "label": "Models", "kind": "folder", "required": true},
            {"name": "source", "label": "Source", "kind": "file", "mode": "path"},
            {"name": "out", "label": "Out", "kind": "file", "mode": "save", "required": true},
            {"name": "report", "label": "Report", "kind": "file", "mode": "save"}]}]}"#,
    )
    .unwrap();
    // Keeps the request RustGIS wrote, and answers with no layers.
    std::fs::write(plugin.join("run.sh"), "read -r line\nprintf '%s' \"$line\" > request.json\necho '{\"ok\":{\"layers\":[]}}'\n").unwrap();
    let cmd = r#"gp.run={"tool":"plugin:conv/c","params":{"models":"models","out":"result.gpkg"}}"#;
    let out = command(&dir, &["run", "--plugin", "conv", "--cmd", cmd]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let request: serde_json::Value = serde_json::from_slice(&std::fs::read(plugin.join("request.json")).unwrap()).unwrap();
    // Full paths from the folder the run was started in, not the plugin's; nothing created.
    for (name, file) in [("models", "models"), ("out", "result.gpkg")] {
        let given = std::path::Path::new(request["params"][name].as_str().unwrap());
        assert!(given.is_absolute() && given.ends_with(file) && !given.starts_with(&plugin), "{request}");
    }
    assert!(!dir.0.join("result.gpkg").exists());
    // A batch would hand every input the same file to write, each over the last.
    let batch = r#"gp.batch={"tool":"plugin:conv/c","inputs":["Cities","Countries"],"params":{"models":"models","out":"result.gpkg"}}"#;
    let out = command(&dir, &["run", "--plugin", "conv", "--sample", "--cmd", batch]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("every item of a batch"), "{said}");
    // A file the project reads isn't one to write over: the plugin never gets its path.
    std::fs::remove_file(plugin.join("request.json")).unwrap();
    std::fs::write(
        dir.0.join("kept.geojson"),
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#,
    )
    .unwrap();
    let add = r#"layer.addData={"path":"kept.geojson"}"#;
    let over = r#"gp.run={"tool":"plugin:conv/c","params":{"models":"models","out":"kept.geojson"}}"#;
    let out = command(&dir, &["run", "--plugin", "conv", "--cmd", add, "--cmd", over]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("source of layer"), "{said}");
    assert!(!plugin.join("request.json").exists());
    // Nor is a file the run itself reads, however it is spelled.
    let same = r#"gp.run={"tool":"plugin:conv/c","params":{"models":"models","source":"kept.geojson","out":"./kept.geojson"}}"#;
    let out = command(&dir, &["run", "--plugin", "conv", "--cmd", same]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("the run reads"), "{said}");
    assert!(!plugin.join("request.json").exists());
    // Nor two files to write at one path: the second would replace the first.
    let twice = r#"gp.run={"tool":"plugin:conv/c","params":{"models":"models","out":"new.txt","report":"./new.txt"}}"#;
    let out = command(&dir, &["run", "--plugin", "conv", "--cmd", twice]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("same file to write"), "{said}");
    assert!(!plugin.join("request.json").exists());
}
