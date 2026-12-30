use super::{
    AppRuntime, SaveTermDictionaryInput, SaveTranslationProfileInput, SubtitleJobInput,
    TermDictionaryView, TranslationProfileView,
};
use hinomo_core::domain::{SubtitleOutputOptions, TermDictionary, TermEntry, TranslationLocation};
use hinomo_runtime::persistence::StoredTranslationProfile;
use hinomo_runtime::pipeline::{
    SttEngineParams, SubtitleJobSpec, STT_KOTOBA_WHISPER_ENGINE_ID, STT_WHISPERX_ENGINE_ID,
};
use hinomo_runtime::scheduler::SubtitleTranslationConfig;
use hinomo_runtime::translate::{SessionApproval, TranslationEndpoint};
use std::num::NonZeroUsize;
use uuid::Uuid;

impl AppRuntime {
    pub fn list_translation_profiles(&self) -> Result<Vec<TranslationProfileView>, String> {
        let profiles = self
            .sqlite
            .list_translation_profiles()
            .map_err(|error| error.to_string())?;
        let mut views = Vec::with_capacity(profiles.len());
        for profile in profiles {
            let has_credential = match profile.credential_id.as_deref() {
                Some(cid) => self.secrets.get(cid).ok().flatten().is_some(),
                None => false,
            };
            views.push(TranslationProfileView {
                id: profile.id,
                name: profile.name,
                base_url: profile.base_url,
                model: profile.model,
                is_local: profile.is_local,
                has_credential,
            });
        }
        Ok(views)
    }

    pub fn save_translation_profile(
        &self,
        input: SaveTranslationProfileInput,
    ) -> Result<TranslationProfileView, String> {
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("profile-{}", Uuid::new_v4()));
        let name = input.name.trim().to_owned();
        let base_url = input.base_url.trim().to_owned();
        let model = input.model.trim().to_owned();
        if name.is_empty() || base_url.is_empty() || model.is_empty() {
            return Err("Profile name, base URL, and model are required".to_owned());
        }

        // Validate endpoint security and honest local/remote flag before touching SecretStore.
        let validated =
            TranslationEndpoint::new(&base_url, &model, None).map_err(|error| error.to_string())?;
        let actual_is_local = validated.location() == TranslationLocation::Local;
        if input.is_local != actual_is_local {
            return Err(
                "Profile location mismatch: local must use a loopback URL and remote must use HTTPS"
                    .to_owned(),
            );
        }

        let _profile_guard = self
            .profile_lock
            .lock()
            .map_err(|_| "translation profile lock poisoned".to_owned())?;
        let existing = self
            .sqlite
            .load_translation_profile(&id)
            .map_err(|error| error.to_string())?;
        let existing_credential_id = existing
            .as_ref()
            .and_then(|profile| profile.credential_id.clone());

        let new_api_key = input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        // MINOR-1: Block silently carrying an existing API key over to a different origin or local/remote mode.
        if let (Some(prev), Some(_)) = (existing.as_ref(), existing_credential_id.as_ref()) {
            let prev_origin = TranslationEndpoint::new(&prev.base_url, &prev.model, None)
                .map(|ep| ep.url().origin().ascii_serialization())
                .ok();
            let new_origin = validated.url().origin().ascii_serialization();
            let origin_changed = prev_origin.as_deref() != Some(new_origin.as_str());
            let location_changed = prev.is_local != input.is_local;
            if (origin_changed || location_changed) && new_api_key.is_none() && !input.clear_api_key
            {
                return Err(
                    "Changing endpoint origin or local/remote mode requires entering a new API key or explicitly clearing the stored key"
                        .to_owned(),
                );
            }
        }

        // MAJOR-2: Copy-on-Write UUID swap so SQLite failures never corrupt or lose an existing Keyring key.
        let (credential_id, created_credential_id, old_credential_to_delete) =
            if input.clear_api_key {
                (None, None, existing_credential_id)
            } else if let Some(api_key) = new_api_key {
                let fresh = format!("hinomo-translation-{}", Uuid::new_v4());
                self.secrets
                    .set(&fresh, api_key)
                    .map_err(|_| "failed to save API key to OS keyring".to_string())?;
                (Some(fresh.clone()), Some(fresh), existing_credential_id)
            } else {
                (existing_credential_id, None, None)
            };

        let stored = StoredTranslationProfile {
            id: id.clone(),
            name: name.clone(),
            base_url: base_url.clone(),
            model: model.clone(),
            is_local: input.is_local,
            credential_id: credential_id.clone(),
        };
        if let Err(error) = self.sqlite.save_translation_profile(&stored) {
            if let Some(fresh_cid) = created_credential_id.as_deref() {
                let _ = self.secrets.delete(fresh_cid);
            }
            return Err(error.to_string());
        }

        // Delete superseded/cleared credential only after SQLite commit succeeds.
        if let Some(old_cid) = old_credential_to_delete.as_deref() {
            if Some(old_cid) != credential_id.as_deref() {
                let _ = self.secrets.delete(old_cid);
            }
        }

        let has_credential = match credential_id.as_deref() {
            Some(cid) => self.secrets.get(cid).ok().flatten().is_some(),
            None => false,
        };
        Ok(TranslationProfileView {
            id,
            name,
            base_url,
            model,
            is_local: input.is_local,
            has_credential,
        })
    }

    pub fn delete_translation_profile(&self, id: &str) -> Result<bool, String> {
        let _profile_guard = self
            .profile_lock
            .lock()
            .map_err(|_| "translation profile lock poisoned".to_owned())?;
        let Some(existing) = self
            .sqlite
            .load_translation_profile(id)
            .map_err(|error| error.to_string())?
        else {
            return Ok(false);
        };
        // Delete Keyring secret first so failures keep the SQLite reference intact for retry.
        if let Some(cid) = existing.credential_id.as_deref() {
            self.secrets
                .delete(cid)
                .map_err(|_| "failed to delete API key from OS keyring".to_string())?;
        }
        self.sqlite
            .delete_translation_profile(id)
            .map_err(|error| error.to_string())
    }

    pub fn list_term_dictionaries(&self) -> Result<Vec<TermDictionaryView>, String> {
        let items = self
            .sqlite
            .list_term_dictionaries()
            .map_err(|error| error.to_string())?;
        Ok(items
            .into_iter()
            .map(|(name, dict)| TermDictionaryView {
                name,
                entries: dict.entries,
            })
            .collect())
    }

    pub fn save_term_dictionary(
        &self,
        input: SaveTermDictionaryInput,
    ) -> Result<TermDictionaryView, String> {
        let name = input.name.trim().to_owned();
        if name.is_empty() {
            return Err("Term Dictionary name is required".to_owned());
        }
        let mut entries = Vec::with_capacity(input.entries.len());
        for entry in input.entries {
            let source = entry.source.trim().to_owned();
            let target = entry.target.trim().to_owned();
            if source.is_empty() || target.is_empty() {
                return Err(
                    "Every Term Dictionary entry requires source and target text".to_owned(),
                );
            }
            entries.push(TermEntry { source, target });
        }
        let dict = TermDictionary {
            entries: entries.clone(),
        };
        self.sqlite
            .save_term_dictionary(&name, &dict)
            .map_err(|error| error.to_string())?;
        Ok(TermDictionaryView { name, entries })
    }

    pub fn delete_term_dictionary(&self, name: &str) -> Result<bool, String> {
        self.sqlite
            .delete_term_dictionary(name)
            .map_err(|error| error.to_string())
    }

    pub(super) fn build_subtitle_job_spec(
        &self,
        job_id: &str,
        private_mode: bool,
        input: &SubtitleJobInput,
    ) -> Result<SubtitleJobSpec, String> {
        let mut stt_params = if self.apple_mps() {
            if input.dry_run_stt {
                return Err("Apple Silicon requires a real speech recognition engine".into());
            }
            if !(input.write_srt || input.dual_subtitles || input.soft_mux) {
                return Err("Choose an SRT file, dual subtitles or an embedded track".into());
            }
            match input.stt_engine_id.as_str() {
                STT_KOTOBA_WHISPER_ENGINE_ID => SttEngineParams::kotoba_whisper_mps(),
                STT_WHISPERX_ENGINE_ID => SttEngineParams::whisperx_mps(),
                other => return Err(format!("unsupported STT Engine: {other}")),
            }
        } else {
            match input.stt_engine_id.as_str() {
                STT_KOTOBA_WHISPER_ENGINE_ID => SttEngineParams::kotoba_whisper(),
                STT_WHISPERX_ENGINE_ID => SttEngineParams::whisperx(),
                other => return Err(format!("unsupported STT Engine: {other}")),
            }
        };
        stt_params.language = input.source_language.trim().to_owned();
        if self.apple_mps() {
            stt_params.language.make_ascii_lowercase();
        }
        stt_params.dry_run_stt = input.dry_run_stt;
        stt_params.validate().map_err(|error| error.to_string())?;
        let stt_command = self.resolve_engine_command(&stt_params.engine_id)?;

        let remote_id = input
            .remote_profile_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let local_id = input
            .local_profile_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if self.apple_mps() {
            let translating = local_id.is_some() || (remote_id.is_some() && !input.local_only);
            if input.dual_subtitles && !translating {
                return Err("Dual subtitles require a translation profile".into());
            }
            if translating && input.target_language.trim().is_empty() {
                return Err("Choose a target language for translation".into());
            }
        }

        let remote = match remote_id {
            Some(id) => {
                let profile = self
                    .sqlite
                    .load_translation_profile(id)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| format!("remote Translation Profile not found: {id}"))?;
                let endpoint = TranslationEndpoint::new(
                    &profile.base_url,
                    &profile.model,
                    profile.credential_id,
                )
                .map_err(|error| error.to_string())?;
                if endpoint.location() != TranslationLocation::Remote {
                    return Err("selected remote profile is not a remote HTTPS endpoint".to_owned());
                }
                Some(endpoint)
            }
            None => None,
        };

        let local = match local_id {
            Some(id) => {
                let profile = self
                    .sqlite
                    .load_translation_profile(id)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| format!("local Translation Profile not found: {id}"))?;
                let endpoint = TranslationEndpoint::new(
                    &profile.base_url,
                    &profile.model,
                    profile.credential_id,
                )
                .map_err(|error| error.to_string())?;
                if endpoint.location() != TranslationLocation::Local {
                    return Err("selected local profile is not a loopback endpoint".to_owned());
                }
                Some(endpoint)
            }
            None => None,
        };

        let approval = if private_mode && input.approve_private_remote {
            let endpoint = remote
                .as_ref()
                .filter(|_| !input.local_only)
                .ok_or("private approval requires a remote profile")?;
            let origin = endpoint.url().origin().ascii_serialization();
            if input.approved_private_remote_origin.as_deref() != Some(origin.as_str()) {
                return Err("private approval origin missing or changed".into());
            }
            let id = input
                .private_remote_approval_id
                .as_deref()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or("missing private approval ID")?;
            if !self
                .used_approvals
                .lock()
                .map_err(|_| "approval registry unavailable")?
                .insert(id)
            {
                return Err("private approval already consumed".into());
            }
            Some(SessionApproval::explicitly_approve(job_id, endpoint))
        } else {
            None
        };
        let translation = if remote.is_some() || local.is_some() {
            let dictionary = match input
                .dictionary_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(name) => self
                    .sqlite
                    .load_term_dictionary(name)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| format!("Term Dictionary not found: {name}"))?,
                None => TermDictionary::default(),
            };
            let local_required_vram_mb = if local.is_some() {
                input.local_required_vram_mb.max(1)
            } else {
                0
            };
            let chunk_lines = NonZeroUsize::new(input.chunk_lines.unwrap_or(4))
                .ok_or_else(|| "chunk_lines must be at least 1".to_owned())?;
            Some(SubtitleTranslationConfig {
                target_language: input.target_language.trim().to_owned(),
                dictionary,
                chunk_lines,
                overlap: 1,
                remote,
                local,
                local_required_vram_mb,
                approval,
                local_only: input.local_only,
            })
        } else {
            None
        };

        Ok(SubtitleJobSpec {
            stt_command,
            stt_params,
            translation,
            output_options: SubtitleOutputOptions {
                write_srt: input.write_srt,
                dual_subtitles: input.dual_subtitles,
                soft_mux: input.soft_mux,
                target_language: input.target_language.trim().to_owned(),
            },
            required_vram_mb: 0,
        })
    }
}
