import { expect, test } from "vitest";
import { pastedImagePaths, pastedImages } from "./paste";

const file = (type: string) => new File([new Uint8Array([1])], "x", { type });
const item = (f: File, kind = "file") => ({ kind, type: f.type, getAsFile: () => f }) as unknown as DataTransferItem;
const data = (items: DataTransferItem[], files: File[] = []) => ({ items: items as unknown as DataTransferItemList, files: files as unknown as FileList });

test("pega as imagens dos itens colados e ignora o resto", () => {
  const png = file("image/png");
  expect(pastedImages(data([item(png), item(file("text/plain"))], [png]))).toEqual([png]);
});

test("usa a lista de arquivos quando os itens não trazem a imagem", () => {
  const jpg = file("image/jpeg");
  expect(pastedImages(data([], [jpg, file("application/pdf")]))).toEqual([jpg]);
  expect(pastedImages(data([]))).toEqual([]);
});

test("reconhece imagens copiadas no gerenciador de arquivos", () => {
  expect(pastedImagePaths("copy\nfile:///home/eu/Imagens/tela%201.png\nfile:///tmp/b.JPG")).toEqual(["/home/eu/Imagens/tela 1.png", "/tmp/b.JPG"]);
});

test("texto comum ou arquivos que não são imagem continuam como texto", () => {
  expect(pastedImagePaths("olá mundo")).toEqual([]);
  expect(pastedImagePaths("file:///tmp/a.png\nfile:///tmp/notas.txt")).toEqual([]);
  expect(pastedImagePaths("")).toEqual([]);
});
