// Same image preparation for thread and board posts.
export interface PostImage { name: string; mime: string; data: string }
export async function preparePostImage(image: PostImage, file: File): Promise<void> {
  let blob: Blob = file;
  if (file.size > 8 << 20 || /bmp|tiff/.test(file.type)) {
    const bitmap = await createImageBitmap(file);
    try {
      const canvas = document.createElement("canvas");
      const scale = Math.min(1, 4096 / Math.max(bitmap.width, bitmap.height));
      canvas.width = Math.max(1, Math.round(bitmap.width * scale));
      canvas.height = Math.max(1, Math.round(bitmap.height * scale));
      const ctx = canvas.getContext("2d");
      if (!ctx) throw new Error();
      ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      const encode = (type: string, quality?: number) => new Promise<Blob>((ok, fail) =>
        canvas.toBlob(b => b ? ok(b) : fail(new Error()), type, quality));
      blob = await encode("image/png");
      if (blob.size > 8 << 20) blob = await encode("image/webp", .92);
      if (blob.size > 8 << 20) blob = await encode("image/webp", .78);
      if (blob.size > 8 << 20) throw new Error();
      image.mime = blob.type;
      image.name = image.name.replace(/\.[^.]*$/, "") + "." + blob.type.slice(6);
    } finally { bitmap.close(); }
  }
  const data = await new Promise<string>((ok, fail) => {
    const reader = new FileReader();
    reader.onloadend = () => {
      const encoded = String(reader.result || "").split(",")[1];
      if (encoded) ok(encoded); else fail(new Error());
    };
    reader.readAsDataURL(blob);
  });
  image.data = data;
}
