"use client";

import { Download, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { Install } from "../install";
import { release } from "@/lib/release";

export function ReleaseLink() {
  return (
    <a href={release} className="key releaseLink">
      <span aria-hidden>&gt;</span>Download release files
    </a>
  );
}

export function DownloadActions() {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const wide = matchMedia("(min-width:1090px) and (min-height:690px)");
    const close = () => dialog.current?.close();
    wide.addEventListener("change", close);
    return () => wide.removeEventListener("change", close);
  }, []);
  return (
    <>
      <div className="actions">
        <a className="key downloads" href={release}>
          <Download size={17} />
          Downloads
        </a>
        <button
          className="key launch"
          aria-haspopup="dialog"
          onClick={() => dialog.current?.showModal()}
        >
          <Download size={17} />
          Install Tokonomi
        </button>
      </div>
      <div id="quickInstall">
        <Install />
      </div>
      <dialog
        ref={dialog}
        id="downloadDialog"
        aria-labelledby="install-title"
        onClick={(event) => {
          if (event.target !== dialog.current) return;
          const box = event.currentTarget.getBoundingClientRect();
          if (
            event.clientX < box.left ||
            event.clientX > box.right ||
            event.clientY < box.top ||
            event.clientY > box.bottom
          )
            dialog.current.close();
        }}
      >
        <header>
          <strong id="install-title">Install Tokonomi</strong>
          <button aria-label="Close installer" onClick={() => dialog.current?.close()}>
            <X size={18} />
          </button>
        </header>
        <Install />
        <ReleaseLink />
      </dialog>
    </>
  );
}
