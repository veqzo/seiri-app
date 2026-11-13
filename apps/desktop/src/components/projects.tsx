import { useState } from "react";
import { CircleX, FolderPlus, FolderTree } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Profiles } from "@/components/profiles";
import { ReleaseDialog } from "@/components/release-dialog";
import type { LibraryModel } from "@/lib/library";
import { useProfiles } from "@/lib/profiles";
import { type Project, type ProjectsModel } from "@/lib/projects";

/** Release is the fallback when undo or recovery cannot work (ADR 0027, "Release"). */
function needsRelease(project: Project): boolean {
  return project.pending || project.stateUnavailable || (!project.available && project.activeProfile !== null);
}

function ProjectProfiles({
  project,
  globalProfile,
  library,
  onEditingChange,
}: {
  project: Project;
  globalProfile: string | null;
  library: LibraryModel;
  onEditingChange: (editing: boolean) => void;
}) {
  const model = useProfiles(project.id);
  return (
    <Profiles
      model={model}
      library={library}
      project={{ id: project.id, name: project.name, globalProfile }}
      onEditingChange={onEditingChange}
    />
  );
}

function blockReason(project: Project): string {
  if (project.pending) return "A pending activation of this project needs recovery first. Use the activation preview to recover it.";
  if (project.stateUnavailable) return "Seiri cannot read the activation state of this project. Release it only if recovery cannot fix it.";
  if (project.activeProfile) return "Undo the active project profile in its activation preview before you relink or remove the project.";
  return "";
}

export function Projects({
  model,
  library,
  onEditingChange,
}: {
  model: ProjectsModel;
  library: LibraryModel;
  onEditingChange: (editing: boolean) => void;
}) {
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [editing, setEditing] = useState(false);
  const [releasing, setReleasing] = useState(false);
  const { selected, available, loading, working, loadError } = model;
  const busy = loading || working || editing;

  function editingChange(value: boolean) {
    setEditing(value);
    onEditingChange(value);
    // An apply, undo or release in the preview changes the active profile of the project.
    if (!value) model.reload();
  }
  async function act(action: () => Promise<string>, success: string) {
    setMessage("");
    setError("");
    const failure = await action();
    if (failure) setError(failure);
    else setMessage(success);
  }

  const reason = selected ? blockReason(selected) : "";
  return (
    <>
      <div className="page-heading">
        <div>
          <h1>Projects</h1>
          <p>Personal Claude Code setups per project folder. Seiri writes no file of its own into the project.</p>
        </div>
        <Button
          disabled={!available || busy || !!loadError}
          onClick={() => void act(model.add, "Project list updated.")}
        >
          <FolderPlus aria-hidden="true" />
          Add project
        </Button>
      </div>
      <p role="status" className="profile-status">
        {loading ? "Loading projects…" : working ? "Working…" : message}
      </p>
      {!available && (
        <p className="profile-notice">
          Open the desktop app to register projects. Browser preview has no access to local folders.
        </p>
      )}
      {(loadError || error) && (
        <div className="profile-error" role="alert">
          <CircleX aria-hidden="true" />
          <div>
            <strong>{loadError ? "Projects could not be loaded" : "The project action failed"}</strong>
            <p>{loadError || error}</p>
            {loadError && (
              <Button variant="outline" onClick={model.reload}>
                Retry
              </Button>
            )}
          </div>
        </div>
      )}
      {model.skipped > 0 && (
        <p className="profile-notice" role="status">
          {model.skipped} project {model.skipped === 1 ? "record was" : "records were"} skipped. Check
          invalid files or links in ~/.seiri/projects, then reload.
        </p>
      )}
      {model.projects.length === 0 ? (
        !loading &&
        !loadError &&
        available && (
          <section className="profile-region" aria-label="Projects">
            <div className="empty-state">
              <FolderTree className="empty-icon" aria-hidden="true" />
              <h2>No projects yet</h2>
              <p>Add a project folder to give it its own Claude Code setup.</p>
              <Button disabled={busy} onClick={() => void act(model.add, "Project list updated.")}>
                Add project
              </Button>
            </div>
          </section>
        )
      ) : (
        <>
          <div className="library-list project-list" role="region" aria-label="Registered projects" tabIndex={0}>
            {model.projects.map((project) => (
              <button
                key={project.id}
                className="library-row project-row"
                aria-pressed={selected?.id === project.id}
                disabled={busy}
                onClick={() => {
                  setMessage("");
                  setError("");
                  model.select(project.id);
                }}
              >
                <span className="project-row-text">
                  <span className="project-name" title={project.name}>{project.name}</span>
                  <span className="library-name project-path" title={project.path}>{project.path}</span>
                </span>
                <span className="project-row-pills">
                  {!project.available && <span className="doctor-pill error">Unavailable</span>}
                  {project.pending && <span className="doctor-pill warning">Pending</span>}
                  {project.activeProfile && <span className="doctor-pill info">{project.activeProfile}</span>}
                </span>
              </button>
            ))}
          </div>
          {selected && (
            <>
              <div className="profile-toolbar">
                <span className="count-label" title={selected.path}>
                  {selected.name}
                  {selected.available ? "" : " · Folder unavailable"}
                </span>
                <div className="profile-actions">
                  <Button
                    variant="outline"
                    disabled={busy || !!reason}
                    onClick={() => void act(() => model.relink(selected.id), `Project "${selected.name}" relinked.`)}
                  >
                    Relink
                  </Button>
                  <Button
                    variant="outline"
                    disabled={busy || !!reason}
                    onClick={() =>
                      void act(
                        () => model.remove(selected.id),
                        `Project "${selected.name}" removed. Its profiles were moved to ~/.seiri/backups.`,
                      )
                    }
                  >
                    Remove
                  </Button>
                  {needsRelease(selected) && (
                    <Button variant="outline" disabled={busy} onClick={() => setReleasing(true)}>
                      Release project
                    </Button>
                  )}
                </div>
              </div>
              {reason && <p className="profile-notice">{reason}</p>}
              {model.globalPending && (
                <p className="profile-notice" role="status">
                  A pending global activation needs recovery. Open Profiles to recover it.
                </p>
              )}
              <ProjectProfiles
                key={selected.id}
                project={selected}
                globalProfile={model.globalProfile}
                library={library}
                onEditingChange={editingChange}
              />
              <ReleaseDialog
                project={selected}
                open={releasing}
                onClose={() => setReleasing(false)}
                onReleased={() => {
                  setReleasing(false);
                  setMessage(`Project "${selected.name}" released. Seiri no longer manages its files.`);
                  model.reload();
                }}
              />
            </>
          )}
        </>
      )}
    </>
  );
}
