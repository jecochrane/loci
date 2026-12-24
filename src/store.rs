//! Atomic metadata persistence.

use crate::model::{WorkspaceMetadata, CURRENT_SCHEMA_VERSION, METADATA_DIRECTORY, METADATA_FILE};
use std::fs;
use std::io;
use std::path::Path;

pub fn metadata_path(workspace: &Path) -> std::path::PathBuf {
    workspace.join(METADATA_DIRECTORY).join(METADATA_FILE)
}

pub fn read(workspace: &Path) -> Result<WorkspaceMetadata, io::Error> {
    read_with_legacy(workspace).map(|(metadata, _)| metadata)
}

pub(crate) fn read_with_legacy(workspace: &Path) -> io::Result<(WorkspaceMetadata, bool)> {
    let path = metadata_path(workspace);
    let result = (|| {
        let bytes = fs::read(&path)?;
        let mut document =
            parse_document(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let legacy = normalize(&mut document)?;
        let metadata: WorkspaceMetadata = serde_json::from_value(document)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        validate_schema(&metadata)?;
        Ok((metadata, legacy))
    })();
    result.map_err(|error: io::Error| {
        io::Error::new(error.kind(), format!("{}: {error}", path.display()))
    })
}

fn parse_document(bytes: &[u8]) -> Result<serde_json::Value, serde_json::Error> {
    use serde::de::{Deserializer, Error, MapAccess, Visitor};

    struct Document;
    impl<'de> Visitor<'de> for Document {
        type Value = serde_json::Value;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a workspace metadata object")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Self::Value, M::Error> {
            let mut object = serde_json::Map::new();
            while let Some((key, value)) = access.next_entry::<String, serde_json::Value>()? {
                if object.insert(key.clone(), value).is_some() {
                    return Err(M::Error::custom(format!(
                        "duplicate workspace metadata property {key}"
                    )));
                }
            }
            Ok(serde_json::Value::Object(object))
        }
    }

    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let document = (&mut deserializer).deserialize_map(Document)?;
    deserializer.end()?;
    Ok(document)
}

fn normalize(document: &mut serde_json::Value) -> io::Result<bool> {
    fn invalid(message: impl Into<String>) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, message.into())
    }
    let object = document
        .as_object_mut()
        .ok_or_else(|| invalid("workspace metadata must be a JSON object"))?;
    if let Some(value) = object.get("min_reader_version") {
        if !value
            .as_u64()
            .is_some_and(|version| version > 0 && version <= u32::MAX.into())
        {
            return Err(invalid(
                "min_reader_version must be a positive 32-bit integer",
            ));
        }
    }
    let aliases = [
        ("SchemaVersion", "schema_version"),
        ("Name", "name"),
        ("Path", "path"),
        ("Branch", "branch"),
        ("ActiveRepos", "active_repos"),
        ("HelperRepos", "helper_repos"),
        ("HelperMode", "helper_mode"),
        ("WorkItem", "work_item"),
        ("Shell", "shell"),
        ("LaunchCommand", "launch_command"),
        ("Model", "model"),
        ("EffectiveLaunchCommand", "effective_launch_command"),
        ("PersistAgentSession", "persist_agent_session"),
        ("AgentSessionId", "agent_session_id"),
        ("AgentSessionName", "agent_session_name"),
        ("Agent", "agent"),
        ("Agency", "agency"),
        ("Yolo", "yolo"),
        ("Neovim", "neovim"),
        ("NeovimLayoutScript", "neovim_layout_script"),
        ("VSCodeProfile", "vscode_profile"),
        ("ResumeCommandTemplate", "resume_command_template"),
        ("StartCommandTemplate", "start_command_template"),
        ("UpdatedAt", "updated_at"),
    ];
    let pascal_case = ["SchemaVersion", "Name", "Path", "Branch"]
        .iter()
        .any(|key| object.contains_key(*key));
    if pascal_case {
        if !["Name", "Path", "Branch"]
            .iter()
            .all(|key| object.get(*key).is_some_and(serde_json::Value::is_string))
        {
            return Err(invalid("legacy metadata requires Name, Path, and Branch"));
        }
        for (old, current) in aliases {
            if object.contains_key(old) && object.contains_key(current) {
                return Err(invalid(format!(
                    "ambiguous workspace metadata contains both {old} and {current}"
                )));
            }
            if let Some(value) = object.remove(old) {
                object.insert(current.into(), value);
            }
        }
    }
    let version = match object.get("schema_version") {
        None if pascal_case => 8,
        Some(value) => value
            .as_u64()
            .filter(|version| *version > 0 && *version <= u32::MAX.into())
            .ok_or_else(|| invalid("schema_version must be a positive 32-bit integer"))?
            as u32,
        None => return Err(invalid("workspace metadata is missing schema_version")),
    };
    if pascal_case && version >= CURRENT_SCHEMA_VERSION {
        return Err(invalid(format!(
            "PascalCase metadata schema {version} is not a supported legacy format"
        )));
    }
    let legacy = version < CURRENT_SCHEMA_VERSION;
    if legacy {
        if let Some(mode) = object.get_mut("helper_mode") {
            match mode.as_str() {
                Some("Junction") => *mode = "junction".into(),
                Some("Copy") => *mode = "copy".into(),
                _ => {}
            }
        }
        // Historical readers defaulted absent repository lists.
        for key in ["active_repos", "helper_repos"] {
            object.entry(key).or_insert_with(|| serde_json::json!([]));
        }
        object.insert("schema_version".into(), CURRENT_SCHEMA_VERSION.into());
    }
    Ok(legacy)
}

fn validate_schema(metadata: &WorkspaceMetadata) -> io::Result<()> {
    if metadata.schema_version < CURRENT_SCHEMA_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "workspace metadata schema {} must be migrated to {} before writing",
                metadata.schema_version, CURRENT_SCHEMA_VERSION
            ),
        ));
    }
    if let Some(version) = metadata.min_reader_version {
        if version == 0 || version > CURRENT_SCHEMA_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "workspace metadata requires reader version {version}; this app supports \
                     {CURRENT_SCHEMA_VERSION}. Upgrade LOCI to use this workspace"
                ),
            ));
        }
    }
    for (name, value) in [
        ("name", &metadata.name),
        ("path", &metadata.path),
        ("branch", &metadata.branch),
    ] {
        if value.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("workspace metadata {name} must not be empty"),
            ));
        }
    }
    Ok(())
}

/// Write metadata without acquiring a lifecycle lock; the caller owns the
/// transaction spanning filesystem mutations and this final metadata update.
pub fn write(workspace: &Path, metadata: &WorkspaceMetadata) -> Result<(), io::Error> {
    validate_schema(metadata)?;
    let path = metadata_path(workspace);
    let mut data = serde_json::to_vec_pretty(metadata)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    data.push(b'\n');
    crate::persistence::atomic_write(&path, &data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        fs::create_dir_all("target").unwrap();
        tempfile::Builder::new()
            .prefix("store-test-")
            .tempdir_in("target")
            .unwrap()
    }

    fn metadata() -> WorkspaceMetadata {
        WorkspaceMetadata {
            schema_version: CURRENT_SCHEMA_VERSION,
            name: "example".into(),
            path: "example".into(),
            branch: "example".into(),
            unknown_fields: serde_json::Map::from_iter([(
                "future".into(),
                serde_json::json!({"nested": [1, 2]}),
            )]),
            ..Default::default()
        }
    }

    #[test]
    fn current_metadata_round_trips_with_unknown_fields() {
        let directory = fixture();
        let mut metadata = metadata();
        write(directory.path(), &metadata).unwrap();
        assert_eq!(read(directory.path()).unwrap(), metadata);
        metadata.branch = "updated".into();
        write(directory.path(), &metadata).unwrap();
        assert_eq!(read(directory.path()).unwrap(), metadata);
        let path = metadata_path(directory.path());
        assert!(fs::read(&path).unwrap().ends_with(b"\n"));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn invalid_write_does_not_replace_current_metadata() {
        let directory = fixture();
        let mut metadata = metadata();
        write(directory.path(), &metadata).unwrap();
        let before = fs::read(metadata_path(directory.path())).unwrap();
        metadata.min_reader_version = Some(CURRENT_SCHEMA_VERSION + 1);
        assert_eq!(
            write(directory.path(), &metadata).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(metadata_path(directory.path())).unwrap(), before);
    }

    #[test]
    fn missing_corrupt_and_unsupported_metadata_remain_distinct() {
        let directory = fixture();
        assert_eq!(
            read(directory.path()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let path = metadata_path(directory.path());
        crate::persistence::atomic_write(&path, b"{").unwrap();
        assert_eq!(
            read(directory.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        for version in [0, CURRENT_SCHEMA_VERSION + 1] {
            let mut metadata = metadata();
            metadata.min_reader_version = Some(version);
            crate::persistence::atomic_write(&path, &serde_json::to_vec(&metadata).unwrap())
                .unwrap();
            let error = read(directory.path()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("reader"));
        }
    }

    #[test]
    fn legacy_metadata_is_normalized_without_rewriting_or_losing_values() {
        let directory = fixture();
        for version in [None, Some(7), Some(8)] {
            let mut document = serde_json::json!({
                "Name": "example",
                "Path": "example",
                "Branch": "feature",
                "ActiveRepos": ["app"],
                "HelperRepos": ["docs"],
                "HelperMode": "Copy",
                "VSCodeProfile": false,
                "PersistAgentSession": true,
                "AgentSessionId": "01234567-89ab-cdef-0123-456789abcdef",
                "LaunchCommand": "copilot",
                "Model": "custom",
                "ResumeCommandTemplate": "resume {session_id}",
                "StartCommandTemplate": "start {session_id}",
                "future": {"Name": "leave unchanged", "nested": [1, 2]}
            });
            if let Some(version) = version {
                document["SchemaVersion"] = version.into();
            }
            let bytes = serde_json::to_vec(&document).unwrap();
            let path = metadata_path(directory.path());
            crate::persistence::atomic_write(&path, &bytes).unwrap();
            let migrated = read(directory.path()).unwrap();
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(migrated.schema_version, CURRENT_SCHEMA_VERSION);
            assert_eq!(migrated.branch, "feature");
            assert_eq!(migrated.active_repos, ["app"]);
            assert_eq!(migrated.helper_repos, ["docs"]);
            assert_eq!(migrated.helper_mode, crate::model::HelperMode::Copy);
            assert!(!migrated.vscode_profile);
            assert!(migrated.persist_agent_session);
            assert_eq!(
                migrated.agent_session_id.as_deref(),
                document["AgentSessionId"].as_str()
            );
            assert_eq!(migrated.launch_command.as_deref(), Some("copilot"));
            assert_eq!(migrated.model.as_deref(), Some("custom"));
            assert_eq!(
                migrated.resume_command_template.as_deref(),
                Some("resume {session_id}")
            );
            assert_eq!(
                migrated.start_command_template.as_deref(),
                Some("start {session_id}")
            );
            assert_eq!(migrated.unknown_fields["future"], document["future"]);
            write(directory.path(), &migrated).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["helper_mode"], "copy");
            assert!(saved.get("Name").is_none());
            assert_eq!(read(directory.path()).unwrap(), migrated);
        }
    }

    #[test]
    fn compatible_versions_round_trip_and_future_requirements_block_writes() {
        let directory = fixture();
        let path = metadata_path(directory.path());
        for version in [1, 8, CURRENT_SCHEMA_VERSION, CURRENT_SCHEMA_VERSION + 1] {
            let mut original = metadata();
            original.schema_version = version;
            original.min_reader_version = Some(CURRENT_SCHEMA_VERSION);
            let bytes = serde_json::to_vec(&original).unwrap();
            crate::persistence::atomic_write(&path, &bytes).unwrap();
            let mut loaded = read(directory.path()).unwrap();
            assert_eq!(loaded.schema_version, version.max(CURRENT_SCHEMA_VERSION));
            assert_eq!(fs::read(&path).unwrap(), bytes);
            loaded.branch = "updated".into();
            write(directory.path(), &loaded).unwrap();
            assert_eq!(read(directory.path()).unwrap(), loaded);
        }
        let mut incompatible = metadata();
        incompatible.min_reader_version = Some(CURRENT_SCHEMA_VERSION + 1);
        let bytes = serde_json::to_vec(&incompatible).unwrap();
        crate::persistence::atomic_write(&path, &bytes).unwrap();
        let error = read(directory.path()).unwrap_err();
        assert!(error.to_string().contains("Upgrade LOCI"));
        assert!(write(directory.path(), &incompatible).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn ambiguous_or_malformed_metadata_is_rejected_without_changes() {
        let directory = fixture();
        let path = metadata_path(directory.path());
        let valid = serde_json::to_value(metadata()).unwrap();
        let cases = [
            serde_json::json!({"Name":"example","Path":"example","Branch":"main","name":"other"}),
            serde_json::json!({"SchemaVersion":8,"Name":"example","Path":"example"}),
            serde_json::json!({"SchemaVersion":10,"Name":"example","Path":"example","Branch":"main"}),
            serde_json::json!({"name":"example","path":"example","branch":"main"}),
            serde_json::json!([]),
        ];
        let mut documents = cases.to_vec();
        for (key, values) in [
            (
                "schema_version",
                vec![
                    serde_json::json!(0),
                    serde_json::json!(-1),
                    serde_json::json!("9"),
                ],
            ),
            (
                "min_reader_version",
                vec![
                    serde_json::Value::Null,
                    serde_json::json!(0),
                    serde_json::json!("9"),
                ],
            ),
            ("helper_mode", vec![serde_json::json!("unknown")]),
            ("name", vec![serde_json::json!("")]),
            ("active_repos", vec![serde_json::Value::Null]),
        ] {
            for value in values {
                let mut document = valid.clone();
                document[key] = value;
                documents.push(document);
            }
        }
        for document in documents {
            let bytes = serde_json::to_vec(&document).unwrap();
            crate::persistence::atomic_write(&path, &bytes).unwrap();
            let error = read(directory.path()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{document}");
            assert!(error.to_string().contains("workspace.json"));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        let duplicate = br#"{"schema_version":9,"schema_version":10,"name":"example","path":"example","branch":"main","active_repos":[],"helper_repos":[]}"#;
        crate::persistence::atomic_write(&path, duplicate).unwrap();
        let error = read(directory.path()).unwrap_err();
        assert!(error
            .to_string()
            .contains("duplicate workspace metadata property"));
        assert_eq!(fs::read(&path).unwrap(), duplicate);
    }
}
