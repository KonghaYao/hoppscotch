import { Image } from "nsh";

// unplugin-icons emits inline SVG, which may omit the namespace required
// when loading the same artwork as a standalone image.
function source(svg: string) {
  const image = svg.includes("xmlns=")
    ? svg
    : svg.replace("<svg", '<svg xmlns="http://www.w3.org/2000/svg"');
  return `data:image/svg+xml,${encodeURIComponent(image)}`;
}

// Use the same bundled artwork as the editors. NSH treats the SVG as an
// image, so its markup never needs to be inserted into the document.
export function Icon(p: { svg: string; color: string; size: number }) {
  return (
    <Image
      src={source(p.svg)}
      style={{ width: p.size, height: p.size, tintColor: p.color }}
    />
  );
}
