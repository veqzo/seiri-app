import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { storageError } from "@/lib/profiles";

/**
 * Release of a project activation (ADR 0027, "Release"). Release is final and never opens the
 * project folder, so the dialog tells the user to delete leftover temporary files.
 */
export function ReleaseDialog({
  project,
  open,
  onClose,
  onReleased,
}: {
  project: { id: string; name: string; path?: string };
  open: boolean;
  onClose: () => void;
  onReleased: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [acknowledged, setAcknowledged] = useState(false);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const element = dialog.current;
    if (open && !element?.open) element?.showModal();
    if (!open && element?.open) element.close();
  }, [open]);

  function close() {
    setAcknowledged(false);
    setError("");
    onClose();
  }

  async function release() {
    if (!acknowledged || working) return;
    setWorking(true);
    setError("");
    try {
      await invoke("release_project_activation", { project: project.id, acknowledged: true });
      onReleased();
    } catch (error) {
      setError(storageError(error));
    } finally {
      setWorking(false);
      setAcknowledged(false);
    }
  }

  return (
    <dialog
      ref={dialog}
      className="activation-dialog"
      aria-labelledby="release-title"
      aria-describedby="release-description"
      onCancel={(event) => {
        event.preventDefault();
        if (!working) close();
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape") event.stopPropagation();
      }}
    >
      <h2 id="release-title" className="activation-dialog-title">
        Release project
      </h2>
      <div id="release-description">
        <p className="profile-notice">
          Use this when Seiri cannot recover or undo the activation of “{project.name}”, for
          example after the folder moved. Try Undo or Recover first. Seiri stops managing the
          project. The files in the project stay and become unmanaged; files of an interrupted
          activation can be partly written. Seiri blocks a new activation of the same items until
          you remove them. Release cannot be undone; the backups stay.
        </p>
        {project.path && <p className="activation-target">{project.path}</p>}
        <p className="activation-session-warning">
          Delete the <code>.seiri-*.tmp</code> files under <code>&lt;project&gt;/.claude</code>;
          they can hold settings values.
        </p>
      </div>
      <label className="activation-ack">
        <input
          type="checkbox"
          checked={acknowledged}
          disabled={working}
          onChange={(event) => setAcknowledged(event.target.checked)}
        />
        I understand that release is final and the project files stay.
      </label>
      {error && (
        <p role="alert" className="activation-reason">
          {error}
        </p>
      )}
      <p role="status" className="profile-status">
        {working ? "Releasing the project…" : ""}
      </p>
      <div className="profile-actions activation-controls">
        <Button variant="outline" autoFocus disabled={working} onClick={close}>
          Cancel
        </Button>
        <Button disabled={!acknowledged || working} onClick={() => void release()}>
          {working ? "Working…" : "Release"}
        </Button>
      </div>
    </dialog>
  );
}
