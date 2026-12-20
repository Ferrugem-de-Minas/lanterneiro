import { useEffect, useRef, useState } from "react";
import { api, errorText } from "../api";
import { pastedImagePaths, pastedImages } from "../paste";
import { Icon, toast } from "./ui";

/** Imagem guardada pelo app, pronta para um `<img>`. */
export function useImage(path: string | undefined) {
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    if (!path) return setUrl(undefined);
    let made: string | undefined;
    let alive = true;
    api
      .readAttachment(path)
      .then((b) => {
        if (alive) setUrl((made = URL.createObjectURL(new Blob([new Uint8Array(b)]))));
      })
      .catch(() => {});
    return () => {
      alive = false;
      if (made) URL.revokeObjectURL(made);
    };
  }, [path]);
  return url;
}

export function Thumb({ path, onRemove }: { path: string; onRemove?: () => void }) {
  const url = useImage(path);
  const [big, setBig] = useState(false);
  useEffect(() => {
    if (!big) return;
    const close = (e: KeyboardEvent) => e.key === "Escape" && setBig(false);
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [big]);
  return (
    <span className="thumb">
      <button type="button" onClick={() => url && setBig(true)} aria-label="Ver imagem maior">{url && <img src={url} alt="Imagem anexada" />}</button>
      {onRemove && <button type="button" className="thumb-x" onClick={onRemove} aria-label="Tirar imagem">×</button>}
      {big && <button type="button" className="lightbox" onClick={() => setBig(false)} aria-label="Fechar imagem"><img src={url} alt="Imagem anexada" /></button>}
    </span>
  );
}

/** Imagens coladas (Ctrl+V) ou escolhidas. */
export function useAttachments() {
  const [paths, setPaths] = useState<string[]>([]);
  const input = useRef<HTMLInputElement>(null);

  async function add(files: Iterable<Blob | Promise<Blob>>) {
    for (const f of files) {
      try {
        const p = await api.saveAttachment(await f);
        setPaths((prev) => [...prev, p]);
      } catch (e) {
        toast(errorText(e), "bad");
      }
    }
  }

  return {
    paths,
    clear: () => setPaths([]),
    onPaste: (e: React.ClipboardEvent) => {
      const data = e.clipboardData;
      const images = pastedImages(data);
      if (images.length) {
        e.preventDefault();
        add(images);
        return;
      }
      const text = data.getData("text/uri-list") || data.getData("text/plain");
      const copied = pastedImagePaths(text);
      if (copied.length) {
        e.preventDefault();
        add((function* () {
          for (const p of copied) yield api.readImage(p).then((b) => new Blob([new Uint8Array(b)]));
        })());
        return;
      }
      // No Linux a página nem sempre recebe a imagem: pede ao sistema.
      if (!text) {
        api.pasteImage().then((p) => p && setPaths((prev) => [...prev, p])).catch((err) => toast(errorText(err), "bad"));
      }
    },
    button: (
      <>
        <button type="button" className="btn btn-small" onClick={() => input.current?.click()}><Icon name="image" /> Imagem</button>
        <input ref={input} type="file" accept="image/png,image/jpeg,image/gif,image/webp" multiple hidden onChange={(e) => {
          add([...(e.target.files ?? [])]);
          e.target.value = "";
        }} />
      </>
    ),
    list: paths.length > 0 && (
      <div className="thumbs">
        {paths.map((p) => <Thumb key={p} path={p} onRemove={() => setPaths((prev) => prev.filter((x) => x !== p))} />)}
      </div>
    ),
  };
}
