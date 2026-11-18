use super::*;

#[test]
fn single_target_planning_rejects_every_mixed_global_profile() {
    for targets in [
        "'claude', 'codex'",
        "'claude', 'antigravity'",
        "'codex', 'antigravity'",
        "'claude', 'codex', 'antigravity'",
    ] {
        let source = format!("name = 'test'\nscope = 'global'\ntargets = [{targets}]\n");
        let document = ProfileDocument::parse(&source).unwrap();
        for agent in [AgentId::Claude, AgentId::Codex, AgentId::Antigravity] {
            let result = desired_agent_files(&document, Path::new("unused"), Scope::Global, agent);
            assert!(matches!(
                result,
                Err(ActivationError::Unsupported | ActivationError::AntigravityUnsupported)
            ));
        }
    }
}
