/** O que um Ctrl+V trouxe, para decidir de onde tirar as imagens. */

const IMAGE_EXT = /\.(png|jpe?g|gif|webp)$/i;

/** Imagens que vieram como arquivo no evento de colar, sem repetir. */
export function pastedImages(data: Pick<DataTransfer, "items" | "files">): File[] {
  const found: File[] = [];
  for (const item of [...(data.items ?? [])]) {
    if (item.kind !== "file" || !item.type.startsWith("image/")) continue;
    const f = item.getAsFile();
    if (f) found.push(f);
  }
  if (!found.length) found.push(...[...(data.files ?? [])].filter((f) => f.type.startsWith("image/")));
  return found;
}

/**
 * Caminhos de imagens copiadas como arquivo no gerenciador de arquivos, que
 * chegam como texto (`file:///…`). Só conta quando todas as linhas são
 * imagens, para não engolir um texto comum.
 */
export function pastedImagePaths(text: string): string[] {
  const lines = text.split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.startsWith("#") && l !== "copy" && l !== "cut");
  if (!lines.length) return [];
  const paths = lines.map((l) => {
    if (!l.startsWith("file://")) return null;
    try {
      return decodeURIComponent(new URL(l).pathname);
    } catch {
      return null;
    }
  });
  return paths.every((p): p is string => !!p && IMAGE_EXT.test(p)) ? paths : [];
}
