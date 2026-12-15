use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

const LEGACY: &str = "
    SELECT DISTINCT t.worktree_path, p.workspace_root
    FROM projection_threads t JOIN projection_projects p USING (project_id)
    WHERE t.worktree_path IS NOT NULL";
const CURRENT: &str = "
    SELECT DISTINCT CASE WHEN json_valid(t.payload_json)
        THEN json_extract(t.payload_json, '$.worktreePath') END, p.workspace_root
    FROM orchestration_v2_projection_threads t JOIN projection_projects p USING (project_id)";

fn read_roots(path: &Path, roots: &mut Vec<(PathBuf, PathBuf)>) -> rusqlite::Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(std::time::Duration::from_millis(100))?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    for sql in [CURRENT, LEGACY] {
        let Ok(mut statement) = db.prepare(sql) else {
            continue;
        };
        let rows = statement.query_map([], |row| {
            let worktree: String = row.get(0)?;
            let repo: String = row.get(1)?;
            Ok((PathBuf::from(worktree), PathBuf::from(repo)))
        })?;
        roots.extend(
            rows.flatten()
                .filter(|(path, repo)| path.is_absolute() && repo.is_absolute() && path != repo),
        );
    }
    Ok(())
}

pub fn worktree_roots(base: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut roots = Vec::new();
    let data = base.join("userdata");
    for file in ["statev2.sqlite", "state.sqlite"] {
        let _ = read_roots(&data.join(file), &mut roots);
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_generations_without_creating_a_database() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("userdata");
        std::fs::create_dir(&data)?;
        assert!(worktree_roots(temp.path()).is_empty());
        assert_eq!(data.read_dir()?.count(), 0);
        for (name, schema) in [
            ("state.sqlite", "CREATE TABLE projection_threads(project_id, worktree_path);
                INSERT INTO projection_threads VALUES ('p','/tmp/old'),('p',NULL),('other','/tmp/no');"),
            ("statev2.sqlite", r#"CREATE TABLE orchestration_v2_projection_threads(project_id, payload_json);
                INSERT INTO orchestration_v2_projection_threads VALUES ('p','{"worktreePath":"/tmp/new"}'),('p','bad'),('p','{}');"#),
        ] {
            let db = Connection::open(data.join(name))?;
            db.execute_batch("CREATE TABLE projection_projects(project_id, workspace_root);
                INSERT INTO projection_projects VALUES ('p','/code/app');")?;
            db.execute_batch(schema)?;
        }
        assert_eq!(
            worktree_roots(temp.path()),
            vec![
                ("/tmp/new".into(), "/code/app".into()),
                ("/tmp/old".into(), "/code/app".into())
            ]
        );
        Ok(())
    }
}
