import { ChevronLeft, ChevronRight, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { PointerEvent } from "react";
import { Button, Dialog, Modal, ModalOverlay } from "react-aria-components";
import type { Backend } from "./backend.ts";
import { FileActions, FileMessage } from "./FileActions.tsx";
import type { Files } from "./files.ts";
import { about, libraryTitle, picture, thumbnail, turned } from "./library.ts";
import type { Doc } from "./sdk-types.ts";

interface Props {
  backend: Backend;
  photo: Doc;
  files: Files;
  onPrevious?: () => void;
  onNext?: () => void;
  onClose(): void;
}

/** How far a finger goes sideways, in pixels, to turn to the next photo. */
const SWIPE = 50;

/** What a stage does with a finger, or a pen, swept across it: the photos beside this one. */
function useSwipe(onPrevious?: () => void, onNext?: () => void) {
  const from = useRef<{ id: number; x: number; y: number } | null>(null);
  return {
    onPointerDown: (e: PointerEvent) => {
      // A second finger isn't a swipe.
      from.current = e.pointerType === "mouse" || !e.isPrimary ? null : { id: e.pointerId, x: e.clientX, y: e.clientY };
    },
    onPointerUp: (e: PointerEvent) => {
      const start = from.current;
      from.current = null;
      if (start?.id !== e.pointerId) return;
      const [x, y] = [e.clientX - start.x, e.clientY - start.y];
      if (Math.abs(x) < SWIPE || Math.abs(x) < Math.abs(y)) return;
      if (x > 0) onPrevious?.();
      else onNext?.();
    },
    onPointerCancel: () => {
      from.current = null;
    },
  };
}

/** A photo, large, over the window. The arrow keys, or a swipe, go to the ones beside it. */
export function PhotoViewer({ backend, photo, files, onPrevious, onNext, onClose }: Props) {
  const { id } = photo;
  const { picture: fetchPicture } = files;
  useEffect(() => fetchPicture(id), [fetchPicture, id]);
  const state = files.of(id);
  const swipe = useSwipe(onPrevious, onNext);
  return (
    <ModalOverlay className="viewer-over" isOpen onOpenChange={(open) => !open && onClose()}>
      <Modal>
        {/* Around the dialog, which has the focus itself at first. */}
        <div
          onKeyDown={(e) => {
            if (e.key === "ArrowLeft") onPrevious?.();
            if (e.key === "ArrowRight") onNext?.();
          }}
        >
          <Dialog className="viewer" aria-label={libraryTitle(photo)}>
            <header className="viewer-bar">
              <div className="viewer-about">
                <strong>{libraryTitle(photo)}</strong>
                <span>{about(photo)}</span>
              </div>
              <FileActions doc={photo} files={files} />
              <Button className="icon-button" aria-label="Close" onPress={onClose}>
                <X size={20} aria-hidden />
              </Button>
            </header>
            <div className="viewer-stage" {...swipe}>
              <Large key={id} backend={backend} photo={photo} ready={state.ready} />
              <Button className="viewer-step" aria-label="Previous photo" isDisabled={!onPrevious} onPress={onPrevious}>
                <ChevronLeft size={28} aria-hidden />
              </Button>
              <Button className="viewer-step next" aria-label="Next photo" isDisabled={!onNext} onPress={onNext}>
                <ChevronRight size={28} aria-hidden />
              </Button>
            </div>
            <div className="viewer-foot">
              <FileMessage state={state} />
              {state.error && !state.ready && <Button onPress={() => fetchPicture(id)}>Try again</Button>}
            </div>
          </Dialog>
        </div>
      </Modal>
    </ModalOverlay>
  );
}

/** The photo as big as there's room for: its thumbnail until it's here. */
function Large({ backend, photo, ready }: { backend: Backend; photo: Doc; ready: boolean }) {
  const [failed, setFailed] = useState(false);
  const hash = ready ? picture(photo) : thumbnail(photo);
  if (failed && ready) return <p className="viewer-none">This picture can't be shown here. Open it instead.</p>;
  if (!hash || failed) return null;
  const angle = turned(photo);
  return (
    <img
      key={hash}
      className={angle % 180 === 0 ? "large" : "large sideways"}
      data-early={!ready || undefined}
      src={backend.pictureUrl(hash)}
      alt={libraryTitle(photo)}
      draggable={false}
      style={{ transform: `translate(-50%, -50%) rotate(${angle}deg)` }}
      onError={() => ready && setFailed(true)}
    />
  );
}
