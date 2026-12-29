use super::*;

impl Scanner<'_> {
    // Every segment of a session could have contributed to the same old sequence number.
    // Stage the entire set before touching a cursor or a stored event.
    pub(super) fn repair(
        &mut self,
        registry: &Registry,
        tool: Tool,
        session: &str,
        paths: &[PathBuf],
    ) -> Result<Option<usize>, StoreError> {
        let mut positions: Vec<Vec<String>> = Vec::new();
        let mut events = Vec::new();
        let mut limits = Vec::new();
        let mut cursors = Vec::new();
        for path in paths {
            let Ok(Some(mut batch)) = registry.read(tool, path, None) else {
                return Ok(None);
            };
            if !batch.warnings.is_empty() || batch.events.iter().any(|e| e.session_id != session) {
                return Ok(None);
            }
            (self.hook)(ScannedFile {
                collector: self.collector,
                events: &mut batch.events,
            });
            for (index, event) in batch.events.into_iter().enumerate() {
                if positions.len() == index {
                    positions.push(Vec::new());
                }
                if !positions[index].contains(&event.event_id) {
                    positions[index].push(event.event_id.clone());
                }
                events.push(event);
            }
            limits.extend(batch.limits);
            cursors.push(batch.cursor);
        }
        if paths.iter().any(|p| !(self.allowed)(tool, p)) {
            return Ok(None);
        }
        Ok(self
            .store
            .repair_rollouts(session, &cursors, &events, &positions, &limits)?
            .then_some(events.len()))
    }
}
