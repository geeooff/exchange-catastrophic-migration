//! Every change this crate makes to a mailbox: folders, messages, their files,
//! moves; calendars, events, contact folders, contacts and their photos, To Do
//! lists and tasks, inbox rules, categories. Deletions are only for what a
//! trial or a plan created.

use base64::Engine as _;
use serde_json::{Value, json};

use crate::{Error, GraphClient, Result, Transport, encode};

/// Files up to this size go in one request; larger ones through an upload
/// session (Graph takes requests of about 4 MB).
pub const INLINE_FILE_LIMIT: usize = 3 * 1024 * 1024;

/// Bytes per upload session request: a multiple of 320 KiB, as Graph asks.
const UPLOAD_CHUNK: usize = 10 * 320 * 1024;

impl<T: Transport> GraphClient<T> {
    fn send_json(&self, method: &str, url: &str, body: &Value) -> Result<Value> {
        let body = serde_json::to_vec(body).map_err(|e| Error::MalformedResponse(e.to_string()))?;
        let (_, answer) = self.request(
            method,
            url,
            "application/json",
            Some("application/json"),
            &body,
            None,
        )?;
        if answer.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&answer).map_err(|e| Error::MalformedResponse(e.to_string()))
    }

    fn id_of(value: &Value) -> Result<String> {
        value["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::MalformedResponse("created item without id".into()))
    }

    /// The id of the folder `name` under `parent` (the top of the mailbox when
    /// `None`), created when missing.
    pub fn ensure_folder(&self, parent: Option<&str>, name: &str) -> Result<String> {
        let collection = match parent {
            Some(parent) => format!("/me/mailFolders/{}/childFolders", encode(parent)),
            None => "/me/mailFolders".to_owned(),
        };
        let filter = format!("displayName eq '{}'", name.replace('\'', "''"));
        let found = self.get_all(&format!(
            "{collection}?includeHiddenFolders=true&$select=id,displayName&$filter={}",
            encode(&filter)
        ))?;
        if let Some(folder) = found.first() {
            return Self::id_of(folder);
        }
        Self::id_of(&self.send_json("POST", &collection, &json!({ "displayName": name }))?)
    }

    /// Creates a message in a folder from its MIME content. Graph may keep such a
    /// message as a draft: see [`create_message`](Self::create_message).
    pub fn create_from_mime(&self, folder_id: &str, mime: &[u8]) -> Result<String> {
        let body = base64::engine::general_purpose::STANDARD.encode(mime);
        let (_, answer) = self.request(
            "POST",
            &format!("/me/mailFolders/{}/messages", encode(folder_id)),
            "application/json",
            Some("text/plain"),
            body.as_bytes(),
            None,
        )?;
        let value: Value =
            serde_json::from_slice(&answer).map_err(|e| Error::MalformedResponse(e.to_string()))?;
        Self::id_of(&value)
    }

    /// Creates a message in a folder from its JSON resource, which can carry
    /// extended properties only settable at creation (the message flags that
    /// make it a received or sent message rather than a draft).
    pub fn create_message(&self, folder_id: &str, message: &Value) -> Result<String> {
        Self::id_of(&self.send_json(
            "POST",
            &format!("/me/mailFolders/{}/messages", encode(folder_id)),
            message,
        )?)
    }

    /// Attaches a file to a message: in one request up to
    /// [`INLINE_FILE_LIMIT`], else through an upload session. A file with a
    /// `Content-ID` is inline: the HTML body shows it.
    ///
    /// Right after a file, the mailbox may still be storing it: the change key
    /// conflict it answers then passes after a pause (5 s, then 10, 20, 40).
    pub fn attach_file(
        &self,
        message_id: &str,
        name: &str,
        content_type: &str,
        content_id: Option<&str>,
        data: &[u8],
    ) -> Result<()> {
        let mut wait = std::time::Duration::from_secs(5);
        loop {
            match self.attach_once(message_id, name, content_type, content_id, data) {
                Err(Error::Graph { code, message, .. })
                    if (code == "ErrorIrresolvableConflict"
                        || message.contains("ErrorIrresolvableConflict"))
                        && wait <= std::time::Duration::from_secs(40) =>
                {
                    (self.sleep)(wait);
                    wait *= 2;
                }
                other => return other,
            }
        }
    }

    fn attach_once(
        &self,
        message_id: &str,
        name: &str,
        content_type: &str,
        content_id: Option<&str>,
        data: &[u8],
    ) -> Result<()> {
        let base = format!("/me/messages/{}/attachments", encode(message_id));
        if data.len() <= INLINE_FILE_LIMIT {
            let mut file = json!({
                "@odata.type": "#microsoft.graph.fileAttachment",
                "name": name,
                "contentType": content_type,
                "contentBytes": base64::engine::general_purpose::STANDARD.encode(data),
                "isInline": content_id.is_some(),
            });
            if let Some(id) = content_id {
                file["contentId"] = json!(id);
            }
            self.send_json("POST", &base, &file)?;
            return Ok(());
        }
        let mut item = json!({
            "attachmentType": "file",
            "name": name,
            "size": data.len(),
            "contentType": content_type,
            "isInline": content_id.is_some(),
        });
        if let Some(id) = content_id {
            item["contentId"] = json!(id);
        }
        let session = self.send_json(
            "POST",
            &format!("{base}/createUploadSession"),
            &json!({ "AttachmentItem": item }),
        )?;
        let upload = session["uploadUrl"]
            .as_str()
            .ok_or_else(|| Error::MalformedResponse("upload session without uploadUrl".into()))?;
        // The upload URL carries its own authorization: no bearer token.
        for (index, chunk) in data.chunks(UPLOAD_CHUNK).enumerate() {
            let start = index * UPLOAD_CHUNK;
            let range = format!("bytes {start}-{}/{}", start + chunk.len() - 1, data.len());
            let headers = [
                ("Content-Type", "application/octet-stream"),
                ("Content-Range", range.as_str()),
            ];
            let response = self.transport.send("PUT", upload, &headers, chunk)?;
            if !(200..300).contains(&response.status) {
                return Err(Error::Graph {
                    status: response.status,
                    code: "UploadFailed".into(),
                    message: String::from_utf8_lossy(&response.body)
                        .chars()
                        .take(300)
                        .collect(),
                });
            }
        }
        Ok(())
    }

    /// Moves a message to a folder and returns its new id.
    pub fn move_message(&self, message_id: &str, folder_id: &str) -> Result<String> {
        Self::id_of(&self.send_json(
            "POST",
            &format!("/me/messages/{}/move", encode(message_id)),
            &json!({ "destinationId": folder_id }),
        )?)
    }

    /// The id of the element of `collection` whose `field` is `name`, created
    /// when missing.
    fn ensure_named(&self, collection: &str, field: &str, name: &str) -> Result<String> {
        if let Some(id) = self.find_named(collection, field, name)? {
            return Ok(id);
        }
        Self::id_of(&self.send_json("POST", collection, &json!({ field: name }))?)
    }

    /// The id of the calendar `name`, created when missing.
    pub fn ensure_calendar(&self, name: &str) -> Result<String> {
        self.ensure_named("/me/calendars", "name", name)
    }

    /// The id of the contact folder `name`, created when missing.
    pub fn ensure_contact_folder(&self, name: &str) -> Result<String> {
        self.ensure_named("/me/contactFolders", "displayName", name)
    }

    /// The id of the To Do list `name`, created when missing.
    pub fn ensure_todo_list(&self, name: &str) -> Result<String> {
        self.ensure_named("/me/todo/lists", "displayName", name)
    }

    /// Creates an event in a calendar, the default one when `None`. An event
    /// without attendees sends no invitation; with attendees, Graph would send
    /// them one.
    pub fn create_event(&self, calendar_id: Option<&str>, event: &Value) -> Result<String> {
        let url = match calendar_id {
            Some(id) => format!("/me/calendars/{}/events", encode(id)),
            None => "/me/events".to_owned(),
        };
        Self::id_of(&self.send_json("POST", &url, event)?)
    }

    /// Creates a contact in a contact folder, the default one when `None`.
    pub fn create_contact(&self, folder_id: Option<&str>, contact: &Value) -> Result<String> {
        let url = match folder_id {
            Some(id) => format!("/me/contactFolders/{}/contacts", encode(id)),
            None => "/me/contacts".to_owned(),
        };
        Self::id_of(&self.send_json("POST", &url, contact)?)
    }

    /// Sets the photo (JPEG or PNG bytes) of a contact of a contact folder, the
    /// default one when `None`.
    pub fn set_contact_photo(
        &self,
        folder_id: Option<&str>,
        contact_id: &str,
        photo: &[u8],
    ) -> Result<()> {
        let content_type = if photo.starts_with(b"\x89PNG") {
            "image/png"
        } else {
            "image/jpeg"
        };
        let url = match folder_id {
            Some(folder) => format!(
                "/me/contactFolders/{}/contacts/{}/photo/$value",
                encode(folder),
                encode(contact_id)
            ),
            None => format!("/me/contacts/{}/photo/$value", encode(contact_id)),
        };
        self.request(
            "PUT",
            &url,
            "application/json",
            Some(content_type),
            photo,
            None,
        )
        .map(|_| ())
    }

    /// Creates an inbox rule. Needs the `MailboxSettings.ReadWrite` scope.
    pub fn create_inbox_rule(&self, rule: &Value) -> Result<String> {
        Self::id_of(&self.send_json("POST", "/me/mailFolders/inbox/messageRules", rule)?)
    }

    /// Creates a category of the master list, with a color `none` or `preset0`
    /// to `preset24`. Needs the `MailboxSettings.ReadWrite` scope.
    pub fn create_category(&self, name: &str, color: &str) -> Result<String> {
        Self::id_of(&self.send_json(
            "POST",
            "/me/outlook/masterCategories",
            &json!({ "displayName": name, "color": color }),
        )?)
    }

    /// Creates a task in a To Do list.
    pub fn create_task(&self, list_id: &str, task: &Value) -> Result<String> {
        Self::id_of(&self.send_json(
            "POST",
            &format!("/me/todo/lists/{}/tasks", encode(list_id)),
            task,
        )?)
    }
}

/// Half the width of the window an occurrence is looked for in: series recur
/// by the day at the least, so the window holds one unchanged occurrence.
const OCCURRENCE_WINDOW: i64 = 12 * 3600;

impl<T: Transport> GraphClient<T> {
    /// The id of the occurrence of a series that its pattern places at
    /// `original_start` (UTC, `2024-12-30T03:19:13Z`): among the series'
    /// instances around that time, one not yet changed rather than one moved
    /// there. Only reads.
    pub fn occurrence_of(&self, series_id: &str, original_start: &str) -> Result<String> {
        let at = ecm_model::item::parse_utc(original_start).ok_or_else(|| {
            Error::MalformedResponse(format!("{original_start:?} is not a UTC time"))
        })?;
        let instances = self.get_all(&format!(
            "/me/events/{}/instances?startDateTime={}&endDateTime={}&$select=id,start,type&$top=50",
            encode(series_id),
            encode(&ecm_model::item::format_iso(at - OCCURRENCE_WINDOW + 1)),
            encode(&ecm_model::item::format_iso(at + OCCURRENCE_WINDOW - 1)),
        ))?;
        // (starts at the original time, not yet changed, id)
        let mut candidates: Vec<(bool, bool, &str)> = instances
            .iter()
            .filter_map(|instance| {
                let id = instance["id"].as_str()?;
                let start = instance["start"]["dateTime"].as_str()?;
                let start = ecm_model::item::parse_utc(&format!("{start}Z"))?;
                let unchanged = instance["type"].as_str() == Some("occurrence");
                Some((start == at, unchanged, id))
            })
            .collect();
        candidates.sort_by_key(|(on_time, unchanged, _)| (!on_time, !unchanged));
        match candidates.as_slice() {
            [(true, _, id), ..] | [(false, true, id)] => Ok((*id).to_owned()),
            _ => Err(Error::MalformedResponse(format!(
                "no occurrence of the series at {original_start}"
            ))),
        }
    }

    /// Deletes a resource by its path (`/me/calendars/{id}`…). Graph has no
    /// request that moves a calendar, a contact folder, a To Do list, an inbox
    /// rule or a category to Deleted Items: only for what the trials created.
    pub fn delete_resource(&self, path: &str) -> Result<()> {
        self.request("DELETE", path, "application/json", None, &[], None)
            .map(|_| ())
    }

    /// Deletes a contact folder whose contacts are gone. Outlook.com can refuse
    /// an empty one (`ErrorCannotDeleteObject`) and still take its permanent
    /// deletion, which would also take what the folder holds: that is asked for
    /// only on this refusal, and once the folder reads as empty. Only for what
    /// the trials created.
    pub fn delete_empty_contact_folder(&self, folder_id: &str) -> Result<()> {
        let path = format!("/me/contactFolders/{}", encode(folder_id));
        let refusal = match self.delete_resource(&path) {
            Err(Error::Graph {
                status,
                code,
                message,
            }) if code == "ErrorCannotDeleteObject" => Error::Graph {
                status,
                code,
                message,
            },
            other => return other,
        };
        for held in ["contacts", "childFolders"] {
            let page = self.get(&format!("{path}/{held}?$select=id&$top=1"))?;
            match page["value"].as_array() {
                Some(items) if items.is_empty() => {}
                Some(_) => return Err(refusal),
                None => return Err(Error::MalformedResponse("collection without value".into())),
            }
        }
        self.request(
            "POST",
            &format!("{path}/permanentDelete"),
            "application/json",
            None,
            &[],
            None,
        )
        .map(|_| ())
    }

    /// Renames a mail folder.
    pub fn rename_mail_folder(&self, folder_id: &str, name: &str) -> Result<()> {
        self.send_json(
            "PATCH",
            &format!("/me/mailFolders/{}", encode(folder_id)),
            &serde_json::json!({"displayName": name}),
        )
        .map(|_| ())
    }

    /// Moves a mail folder, with what it holds, into Deleted Items.
    pub fn move_mail_folder_to_deleted_items(&self, folder_id: &str) -> Result<()> {
        self.send_json(
            "POST",
            &format!("/me/mailFolders/{}/move", encode(folder_id)),
            &serde_json::json!({"destinationId": "deleteditems"}),
        )
        .map(|_| ())
    }

    /// Removes one occurrence of a series, by its own id: the series keeps it
    /// as a cancelled occurrence. Only for a series without attendees, which
    /// tells no one.
    pub fn remove_occurrence(&self, occurrence_id: &str) -> Result<()> {
        self.request(
            "DELETE",
            &format!("/me/events/{}", encode(occurrence_id)),
            "application/json",
            None,
            &[],
            None,
        )
        .map(|_| ())
    }

    /// Gives one occurrence of a series, by its own id, a start and an end
    /// (UTC) and maybe a subject and a location of its own.
    pub fn change_occurrence(
        &self,
        occurrence_id: &str,
        start: &str,
        end: &str,
        subject: Option<&str>,
        location: Option<&str>,
    ) -> Result<()> {
        let time = |utc: &str| serde_json::json!({"dateTime": utc.trim_end_matches('Z'), "timeZone": "UTC"});
        let mut change = serde_json::json!({"start": time(start), "end": time(end)});
        if let Some(subject) = subject {
            change["subject"] = Value::String(subject.to_owned());
        }
        if let Some(location) = location {
            change["location"] = serde_json::json!({"displayName": location});
        }
        self.send_json(
            "PATCH",
            &format!("/me/events/{}", encode(occurrence_id)),
            &change,
        )
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{GraphClient, testing::FakeTransport};

    #[test]
    fn finds_or_creates_a_folder() {
        let fake = FakeTransport::new([
            (200, r#"{"value":[]}"#.into()),
            (201, r#"{"id":"F1","displayName":"ecm-test"}"#.into()),
            (200, r#"{"value":[{"id":"F2","displayName":"Sub"}]}"#.into()),
        ]);
        let client = GraphClient::new(&fake, "t".into());
        assert_eq!(client.ensure_folder(None, "ecm-test").unwrap(), "F1");
        assert_eq!(client.ensure_folder(Some("F1"), "Sub").unwrap(), "F2");
        let requests = fake.requests.borrow();
        assert!(
            requests[0]
                .1
                .contains("/me/mailFolders?includeHiddenFolders=true")
        );
        assert!(requests[0].1.contains("displayName%20eq%20%27ecm-test%27"));
        assert_eq!(requests[1].0, "POST");
        assert_eq!(requests[1].2, r#"{"displayName":"ecm-test"}"#);
        assert!(requests[2].1.contains("/me/mailFolders/F1/childFolders?"));
    }

    #[test]
    fn creates_messages_from_mime_and_json() {
        let fake = FakeTransport::new([
            (201, r#"{"id":"M1"}"#.into()),
            (201, r#"{"id":"M2"}"#.into()),
        ]);
        let client = GraphClient::new(&fake, "t".into());
        assert_eq!(
            client
                .create_from_mime("F", b"Subject: x\r\n\r\nhi")
                .unwrap(),
            "M1"
        );
        assert_eq!(
            client
                .create_message("F", &json!({ "subject": "x" }))
                .unwrap(),
            "M2"
        );
        let requests = fake.requests.borrow();
        assert_eq!(requests[0].2, "U3ViamVjdDogeA0KDQpoaQ==");
        assert!(
            requests[0]
                .3
                .contains(&("Content-Type".into(), "text/plain".into()))
        );
        assert!(
            requests[1]
                .3
                .contains(&("Content-Type".into(), "application/json".into()))
        );
        assert!(requests[1].1.ends_with("/me/mailFolders/F/messages"));
    }

    #[test]
    fn sends_a_large_file_through_an_upload_session() {
        let size = super::UPLOAD_CHUNK + 10;
        let fake = FakeTransport::new([
            (
                200,
                r#"{"uploadUrl":"https://outlook.office.com/upload/1"}"#.into(),
            ),
            (200, "{}".into()),
            (201, "{}".into()),
        ]);
        let client = GraphClient::new(&fake, "t".into());
        client
            .attach_file("M1", "v.mp4", "video/mp4", None, &vec![7u8; size])
            .unwrap();
        let requests = fake.requests.borrow();
        let range = |i: usize| {
            requests[i]
                .3
                .iter()
                .find(|(name, _)| name == "Content-Range")
                .map(|(_, value)| value.clone())
        };
        assert!(
            requests[0]
                .1
                .ends_with("/me/messages/M1/attachments/createUploadSession")
        );
        assert!(requests[0].2.contains(&format!(r#""size":{size}"#)));
        assert_eq!(requests[1].0, "PUT");
        assert_eq!(requests[1].1, "https://outlook.office.com/upload/1");
        assert!(
            !requests[1]
                .3
                .iter()
                .any(|(name, _)| name == "Authorization")
        );
        assert_eq!(range(1), Some(format!("bytes 0-3276799/{size}")));
        assert_eq!(range(2), Some(format!("bytes 3276800-{}/{size}", size - 1)));
    }

    #[test]
    fn retries_a_file_while_the_previous_one_is_being_stored() {
        let size = super::INLINE_FILE_LIMIT + 10;
        let conflict = r#"{"error":{"code":"ErrorIrresolvableConflict","message":"The change key passed in the request does not match the current change key for the item."}}"#;
        let fake = FakeTransport::new([
            (
                200,
                r#"{"uploadUrl":"https://outlook.office.com/upload/1"}"#.into(),
            ),
            (412, conflict.into()),
            (
                200,
                r#"{"uploadUrl":"https://outlook.office.com/upload/2"}"#.into(),
            ),
            (201, "{}".into()),
        ]);
        GraphClient::new(&fake, "t".into())
            .with_sleep(|_| {})
            .attach_file("M1", "a.mp3", "audio/mpeg", None, &vec![1u8; size])
            .unwrap();
        let requests = fake.requests.borrow();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[3].1, "https://outlook.office.com/upload/2");
    }

    #[test]
    fn attaches_a_small_inline_file_in_one_request() {
        let fake = FakeTransport::new([(201, r#"{"id":"A1"}"#.into())]);
        GraphClient::new(&fake, "t".into())
            .attach_file("M1", "logo.png", "image/png", Some("logo@x"), b"png")
            .unwrap();
        let body: serde_json::Value = serde_json::from_str(&fake.requests.borrow()[0].2).unwrap();
        assert_eq!(body["contentBytes"], "cG5n");
        assert_eq!(body["isInline"], true);
        assert_eq!(body["contentId"], "logo@x");
    }

    #[test]
    fn creates_containers_once_and_items_in_them() {
        let fake = FakeTransport::new([
            (200, r#"{"value":[{"id":"C0","name":"Calendar"}]}"#.into()),
            (201, r#"{"id":"C1","name":"ecm-test"}"#.into()),
            (
                200,
                r#"{"value":[{"id":"F1","displayName":"ecm-test"}]}"#.into(),
            ),
            (200, r#"{"value":[]}"#.into()),
            (201, r#"{"id":"L1"}"#.into()),
            (201, r#"{"id":"E1"}"#.into()),
            (201, r#"{"id":"P1"}"#.into()),
            (200, String::new()),
            (201, r#"{"id":"T1"}"#.into()),
        ]);
        let client = GraphClient::new(&fake, "t".into());
        assert_eq!(client.ensure_calendar("ecm-test").unwrap(), "C1");
        assert_eq!(client.ensure_contact_folder("ecm-test").unwrap(), "F1");
        assert_eq!(client.ensure_todo_list("ecm-test").unwrap(), "L1");
        assert_eq!(
            client
                .create_event(Some("C1"), &json!({"subject": "x"}))
                .unwrap(),
            "E1"
        );
        assert_eq!(
            client
                .create_contact(Some("F1"), &json!({"displayName": "Ann"}))
                .unwrap(),
            "P1"
        );
        client
            .set_contact_photo(Some("F1"), "P1", b"\xff\xd8jpeg")
            .unwrap();
        assert_eq!(
            client.create_task("L1", &json!({"title": "t"})).unwrap(),
            "T1"
        );
        let requests = fake.requests.borrow();
        assert_eq!(requests[1].0, "POST");
        assert!(requests[1].1.ends_with("/me/calendars"));
        assert_eq!(requests[1].2, r#"{"name":"ecm-test"}"#);
        assert!(requests[2].1.contains("/me/contactFolders?"));
        assert_eq!(requests[4].2, r#"{"displayName":"ecm-test"}"#);
        assert!(requests[5].1.ends_with("/me/calendars/C1/events"));
        assert!(requests[6].1.ends_with("/me/contactFolders/F1/contacts"));
        assert_eq!(requests[7].0, "PUT");
        assert!(
            requests[7]
                .1
                .ends_with("/me/contactFolders/F1/contacts/P1/photo/$value")
        );
        assert!(
            requests[7]
                .3
                .iter()
                .any(|(n, v)| n == "Content-Type" && v == "image/jpeg")
        );
        assert!(requests[8].1.ends_with("/me/todo/lists/L1/tasks"));
    }

    #[test]
    fn creates_rules_and_categories() {
        let fake = FakeTransport::new([
            (201, r#"{"id":"R1"}"#.into()),
            (201, r#"{"id":"K1"}"#.into()),
        ]);
        let client = GraphClient::new(&fake, "t".into());
        let rule = json!({"displayName": "ecm-test x", "isEnabled": false});
        assert_eq!(client.create_inbox_rule(&rule).unwrap(), "R1");
        assert_eq!(
            client
                .create_category("ecm-test Famille", "preset9")
                .unwrap(),
            "K1"
        );
        let requests = fake.requests.borrow();
        assert!(
            requests[0]
                .1
                .ends_with("/me/mailFolders/inbox/messageRules")
        );
        assert!(requests[1].1.ends_with("/me/outlook/masterCategories"));
        assert_eq!(
            requests[1].2,
            r#"{"color":"preset9","displayName":"ecm-test Famille"}"#
        );
    }

    #[test]
    fn deletes_a_resource_and_moves_a_mail_folder_to_deleted_items() {
        let fake = FakeTransport::new([(204, String::new()), (201, r#"{"id":"F2"}"#.into())]);
        let client = GraphClient::new(&fake, "t".into());
        client.delete_resource("/me/calendars/C1").unwrap();
        client.move_mail_folder_to_deleted_items("F1").unwrap();
        let requests = fake.requests.borrow();
        assert_eq!(requests[0].0, "DELETE");
        assert!(requests[0].1.ends_with("/me/calendars/C1"));
        assert_eq!(requests[1].0, "POST");
        assert!(requests[1].1.ends_with("/me/mailFolders/F1/move"));
        assert_eq!(requests[1].2, r#"{"destinationId":"deleteditems"}"#);
    }

    #[test]
    fn deletes_for_good_only_a_contact_folder_refused_and_empty() {
        let refused = || {
            (
                403,
                r#"{"error":{"code":"ErrorCannotDeleteObject","message":"Object cannot be deleted."}}"#.to_owned(),
            )
        };
        let empty = || (200, r#"{"value":[]}"#.to_owned());
        let holds = || (200, r#"{"value":[{"id":"X"}]}"#.to_owned());
        let gone = || (204, String::new());
        // What Outlook.com answers, whether the folder ends up deleted, and the
        // requests sent.
        let cases = [
            (vec![gone()], true, vec!["DELETE F%3D"]),
            (
                vec![refused(), empty(), empty(), gone()],
                true,
                vec![
                    "DELETE F%3D",
                    "GET F%3D/contacts?$select=id&$top=1",
                    "GET F%3D/childFolders?$select=id&$top=1",
                    "POST F%3D/permanentDelete",
                ],
            ),
            (
                vec![refused(), holds()],
                false,
                vec!["DELETE F%3D", "GET F%3D/contacts?$select=id&$top=1"],
            ),
            (
                vec![refused(), empty(), holds()],
                false,
                vec![
                    "DELETE F%3D",
                    "GET F%3D/contacts?$select=id&$top=1",
                    "GET F%3D/childFolders?$select=id&$top=1",
                ],
            ),
            // An answer that does not say what the folder holds.
            (
                vec![refused(), (200, "{}".to_owned())],
                false,
                vec!["DELETE F%3D", "GET F%3D/contacts?$select=id&$top=1"],
            ),
            // Another refusal.
            (
                vec![(
                    403,
                    r#"{"error":{"code":"ErrorAccessDenied","message":"No."}}"#.to_owned(),
                )],
                false,
                vec!["DELETE F%3D"],
            ),
        ];
        for (answers, deleted, expected) in cases {
            let fake = FakeTransport::new(answers);
            let client = GraphClient::new(&fake, "t".into());
            assert_eq!(client.delete_empty_contact_folder("F=").is_ok(), deleted);
            let requests = fake.requests.borrow();
            let sent: Vec<String> = requests
                .iter()
                .map(|(method, url, body, _)| {
                    assert_eq!(body, "");
                    let (_, path) = url.split_once("/me/contactFolders/").unwrap();
                    format!("{method} {path}")
                })
                .collect();
            assert_eq!(sent, expected);
        }
    }

    #[test]
    fn finds_changes_and_removes_an_occurrence_of_a_series() {
        let fake = FakeTransport::new([
            (
                200,
                r#"{"value":[
                    {"id":"M","type":"exception","start":{"dateTime":"2024-05-06T10:00:00.0000000","timeZone":"UTC"}},
                    {"id":"O","type":"occurrence","start":{"dateTime":"2024-05-06T08:00:00.0000000","timeZone":"UTC"}}
                ]}"#
                .into(),
            ),
            (200, r#"{"id":"O"}"#.into()),
            (204, String::new()),
            (
                200,
                r#"{"value":[{"id":"M","type":"exception","start":{"dateTime":"2024-05-06T10:00:00.0000000","timeZone":"UTC"}}]}"#.into(),
            ),
        ]);
        let client = GraphClient::new(&fake, "t".into());
        let id = client.occurrence_of("S1", "2024-05-06T08:00:00Z").unwrap();
        assert_eq!(id, "O");
        client
            .change_occurrence(
                &id,
                "2024-05-07T12:00:00Z",
                "2024-05-07T13:00:00Z",
                Some("Yoga"),
                None,
            )
            .unwrap();
        client.remove_occurrence("O2").unwrap();
        // Only an occurrence already moved near that time: refused.
        assert!(client.occurrence_of("S1", "2024-05-06T08:00:00Z").is_err());

        let requests = fake.requests.borrow();
        assert_eq!(requests[0].0, "GET");
        assert!(requests[0].1.contains(
            "/me/events/S1/instances?startDateTime=2024-05-05T20%3A00%3A01Z&endDateTime=2024-05-06T19%3A59%3A59Z&"
        ));
        assert_eq!(requests[1].0, "PATCH");
        assert!(requests[1].1.ends_with("/me/events/O"));
        assert_eq!(
            requests[1].2,
            r#"{"end":{"dateTime":"2024-05-07T13:00:00","timeZone":"UTC"},"start":{"dateTime":"2024-05-07T12:00:00","timeZone":"UTC"},"subject":"Yoga"}"#
        );
        assert_eq!(requests[2].0, "DELETE");
        assert!(requests[2].1.ends_with("/me/events/O2"));
    }
}
