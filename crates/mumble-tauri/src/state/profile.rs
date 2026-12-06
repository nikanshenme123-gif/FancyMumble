//! User profile management: set/update comment and avatar texture.

use mumble_protocol::command;
use tauri::Emitter;

use super::types::blob_marker;
use super::AppState;

impl AppState {
    /// Set the user's comment on the connected server.
    pub async fn set_user_comment(&self, comment: String) -> Result<(), String> {
        let (handle, own_session) = {
            let __session = self.inner.snapshot();
            let state = __session.lock().map_err(|e| e.to_string())?;
            (state.conn.client_handle.clone(), state.conn.own_session)
        };
        match handle {
            Some(h) => {
                h.send(command::SetComment {
                    comment: comment.clone(),
                })
                .await
                .map_err(|e| e.to_string())?;

                if let Some(session) = own_session {
                    let __session = self.inner.snapshot();
                    let _ = __session.lock().ok().and_then(|mut state| {
                        let user = state.users.get_mut(&session)?;
                        user.comment_marker = (!comment.is_empty()).then(|| blob_marker(comment.as_bytes()));
                        user.comment = (!comment.is_empty()).then_some(comment);
                        Some(())
                    });
                    if let Some(app) = self.app_handle() {
                        let _ = app.emit("state-changed", ());
                    }
                }
                Ok(())
            }
            None => Err("Not connected".into()),
        }
    }

    /// Set the user's avatar texture on the connected server.
    pub async fn set_user_texture(&self, texture: Vec<u8>) -> Result<(), String> {
        let (handle, own_session) = {
            let __session = self.inner.snapshot();
            let state = __session.lock().map_err(|e| e.to_string())?;
            (state.conn.client_handle.clone(), state.conn.own_session)
        };
        match handle {
            Some(h) => {
                h.send(command::SetTexture {
                    texture: texture.clone(),
                })
                .await
                .map_err(|e| e.to_string())?;

                if let Some(session) = own_session {
                    let __session = self.inner.snapshot();
                    let _ = __session.lock().ok().and_then(|mut state| {
                        let user = state.users.get_mut(&session)?;
                        user.texture_marker = (!texture.is_empty()).then(|| blob_marker(&texture));
                        user.texture = (!texture.is_empty()).then_some(texture);
                        Some(())
                    });
                    if let Some(app) = self.app_handle() {
                        let _ = app.emit("state-changed", ());
                    }
                }
                Ok(())
            }
            None => Err("Not connected".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::types::UserEntry;

    #[test]
    fn blob_marker_distinguishes_fancy_comments_with_same_prefix() {
        let c1 = r#"<!--FANCY:{"v":1,"avatarBorder":"gold"}-->"#;
        let c2 = r#"<!--FANCY:{"v":1,"avatarBorder":"neon_blue"}-->"#;
        assert_ne!(blob_marker(c1.as_bytes()), blob_marker(c2.as_bytes()));
    }

    #[test]
    fn local_profile_markers_update_when_setting_and_clearing() {
        let mut user = UserEntry::new(1);
        let comment = r#"<!--FANCY:{"v":1,"avatarBorder":"rainbow"}-->"#.to_owned();
        user.comment_marker = (!comment.is_empty()).then(|| blob_marker(comment.as_bytes()));
        user.comment = Some(comment);
        assert!(user.comment_marker.is_some());

        let empty_comment = String::new();
        user.comment_marker = (!empty_comment.is_empty()).then(|| blob_marker(empty_comment.as_bytes()));
        user.comment = (!empty_comment.is_empty()).then_some(empty_comment);
        assert!(user.comment_marker.is_none());

        let png_a = vec![0x89, 0x50, 0x4E, 0x47, 1, 2, 3];
        let png_b = vec![0x89, 0x50, 0x4E, 0x47, 4, 5, 6];
        assert_ne!(blob_marker(&png_a), blob_marker(&png_b));
    }
}
