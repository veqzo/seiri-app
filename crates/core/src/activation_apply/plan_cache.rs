use super::*;

#[derive(Default)]
pub struct PlanCache {
    cached: Option<CachedPlan>,
    codex_cached: Option<CachedCodexPlan>,
    antigravity_cached: Option<CachedAntigravityPlan>,
    group_cached: Option<CachedGroupPlan>,
}
struct CachedGroupPlan {
    token: String,
    created: std::time::Instant,
    plan: GroupPlan,
}
struct CachedAntigravityPlan {
    token: String,
    created: std::time::Instant,
    plan: AntigravityPlan,
}
struct CachedCodexPlan {
    token: String,
    created: std::time::Instant,
    plan: CodexPlan,
}
struct CachedPlan {
    token: String,
    created: std::time::Instant,
    plan: PreparedActivation,
}
#[derive(Serialize)]
pub struct PreparedView {
    #[serde(flatten)]
    pub view: ActivationView,
    pub token: Option<String>,
}
/// The project preview has the shape of the global one (`profile`, `rows`,
/// `toolRulesDeferred`, `activation`) so that one view renders both. Project
/// plans have no per-file comparison rows; the plan carries every change.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPreview {
    pub profile: String,
    pub rows: Vec<crate::activation::PreviewRow>,
    pub tool_rules_deferred: bool,
    pub activation: PreparedView,
}
impl ProjectPreview {
    pub fn new(profile: &str, activation: PreparedView) -> Self {
        Self {
            profile: profile.into(),
            rows: Vec::new(),
            tool_rules_deferred: false,
            activation,
        }
    }
}
impl PlanCache {
    pub fn invalidate(&mut self) {
        self.cached = None;
        self.codex_cached = None;
        self.antigravity_cached = None;
        self.group_cached = None;
    }
    pub fn replace_group(&mut self, draft: GroupDraft) -> Result<PreparedView, ActivationError> {
        self.invalidate();
        let token = if let Some(plan) = draft.plan {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ActivationError::Unavailable)?;
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            self.group_cached = Some(CachedGroupPlan {
                token: token.clone(),
                created: std::time::Instant::now(),
                plan,
            });
            Some(token)
        } else {
            None
        };
        Ok(PreparedView {
            view: draft.view,
            token,
        })
    }
    pub fn take_group(&mut self, token: &str) -> Result<GroupPlan, ActivationError> {
        let cached = self.group_cached.take().ok_or(ActivationError::Expired)?;
        if token != cached.token || cached.created.elapsed() > std::time::Duration::from_secs(300) {
            return Err(ActivationError::Expired);
        }
        Ok(cached.plan)
    }
    pub fn replace_antigravity(
        &mut self,
        draft: AntigravityDraft,
    ) -> Result<PreparedView, ActivationError> {
        self.invalidate();
        let token = if let Some(plan) = draft.plan {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ActivationError::Unavailable)?;
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            self.antigravity_cached = Some(CachedAntigravityPlan {
                token: token.clone(),
                created: std::time::Instant::now(),
                plan,
            });
            Some(token)
        } else {
            None
        };
        Ok(PreparedView {
            view: draft.view,
            token,
        })
    }
    pub fn take_antigravity(&mut self, token: &str) -> Result<AntigravityPlan, ActivationError> {
        let cached = self
            .antigravity_cached
            .take()
            .ok_or(ActivationError::Expired)?;
        if token != cached.token || cached.created.elapsed() > std::time::Duration::from_secs(300) {
            return Err(ActivationError::Expired);
        }
        Ok(cached.plan)
    }
    pub fn replace_codex(&mut self, draft: CodexDraft) -> Result<PreparedView, ActivationError> {
        self.invalidate();
        let token = if let Some(plan) = draft.plan {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ActivationError::Unavailable)?;
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            self.codex_cached = Some(CachedCodexPlan {
                token: token.clone(),
                created: std::time::Instant::now(),
                plan,
            });
            Some(token)
        } else {
            None
        };
        Ok(PreparedView {
            view: draft.view,
            token,
        })
    }
    pub fn take_codex(&mut self, token: &str) -> Result<CodexPlan, ActivationError> {
        let cached = self.codex_cached.take().ok_or(ActivationError::Expired)?;
        if token != cached.token || cached.created.elapsed() > std::time::Duration::from_secs(300) {
            return Err(ActivationError::Expired);
        }
        Ok(cached.plan)
    }
    pub fn replace(&mut self, draft: Draft) -> Result<PreparedView, ActivationError> {
        self.invalidate();
        let token = if let Some(plan) = draft.plan {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ActivationError::Unavailable)?;
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            self.cached = Some(CachedPlan {
                token: token.clone(),
                created: std::time::Instant::now(),
                plan,
            });
            Some(token)
        } else {
            None
        };
        Ok(PreparedView {
            view: draft.view,
            token,
        })
    }
    pub fn take(&mut self, token: &str) -> Result<PreparedActivation, ActivationError> {
        self.take_at(token, std::time::Instant::now())
    }
    fn take_at(
        &mut self,
        token: &str,
        now: std::time::Instant,
    ) -> Result<PreparedActivation, ActivationError> {
        let cached = self.cached.take().ok_or(ActivationError::Expired)?;
        if token != cached.token
            || now.saturating_duration_since(cached.created) > std::time::Duration::from_secs(300)
        {
            return Err(ActivationError::Expired);
        }
        Ok(cached.plan)
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn blocked_link_errors_explain_the_temporary_restriction() {
        let change = ActivationError::from(TransactionError::SkillLinkUnavailable).to_string();
        assert!(change.contains("temporarily unavailable"));
        assert!(change.contains("copies"));
        let recovery = ActivationError::from(TransactionError::SkillLinkRecovery).to_string();
        assert!(recovery.contains("pending activation"));
        assert!(recovery.contains("backup remain in place"));
    }

    #[test]
    fn previews_allow_unchanged_managed_links_and_gate_mutations_for_both_agents() {
        for target in [
            TargetFile::SkillLink {
                name: "demo".into(),
            },
            TargetFile::CodexSkillLink {
                name: "demo".into(),
            },
        ] {
            let current = Some(b"1-2-3".to_vec());
            let unchanged = FileChange {
                target: target.clone(),
                expected: current.clone(),
                replacement: current.clone(),
            };
            assert!(ensure_preview_links(&[unchanged]).is_ok());
            for replacement in [None, Some(b"4-5-6".to_vec())] {
                let change = FileChange {
                    target: target.clone(),
                    expected: current.clone(),
                    replacement,
                };
                assert!(ensure_preview_links(&[change]).is_ok());
            }
        }
    }

    #[test]
    fn all_platforms_use_copy_even_for_explicit_link_mode() {
        assert_eq!(effective_skill_mode(SkillMode::Link, true), SkillMode::Copy);
        assert_eq!(effective_skill_mode(SkillMode::Copy, true), SkillMode::Copy);
        assert_eq!(
            effective_skill_mode(SkillMode::Link, false),
            SkillMode::Copy
        );
    }
    fn draft() -> Draft {
        Draft {
            view: ActivationView::empty(),
            plan: Some(PreparedActivation {
                profile: "test".into(),
                profile_source: String::new(),
                id: unique_id(),
                changes: vec![],
                sources: BTreeMap::new(),
                links: BTreeMap::new(),
                mcp: BTreeMap::new(),
                vault: Arc::new(NativeSecretStore),
                project: None,
            }),
        }
    }
    #[test]
    fn tokens_are_random_single_use_and_refresh_replaces_the_old_plan() {
        let mut cache = PlanCache::default();
        let first = cache.replace(draft()).unwrap().token.unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|c| c.is_ascii_hexdigit()));
        assert!(cache.take(&first).is_ok());
        assert_eq!(cache.take(&first).err(), Some(ActivationError::Expired));
        let old = cache.replace(draft()).unwrap().token.unwrap();
        let new = cache.replace(draft()).unwrap().token.unwrap();
        assert_ne!(old, new);
        assert_eq!(cache.take(&old).err(), Some(ActivationError::Expired));
        assert_eq!(cache.take(&new).err(), Some(ActivationError::Expired));
    }
    #[test]
    fn expired_or_invalidated_plans_cannot_be_used() {
        let mut cache = PlanCache::default();
        let token = cache.replace(draft()).unwrap().token.unwrap();
        assert_eq!(
            cache
                .take_at(
                    &token,
                    std::time::Instant::now() + std::time::Duration::from_secs(301)
                )
                .err(),
            Some(ActivationError::Expired)
        );
        let token = cache.replace(draft()).unwrap().token.unwrap();
        cache.invalidate();
        assert_eq!(cache.take(&token).err(), Some(ActivationError::Expired));
    }
}
