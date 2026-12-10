"use strict";

(() => {
  const maxArchiveBytes = 32 * 1024 * 1024;
  const maxEntries = 4096;
  const maxXmlBytes = 512 * 1024;
  const maxChapterBytes = 512 * 1024;
  const maxChapterPathBytes = 512;
  const maxLabelCharacters = 160;
  const opfNamespace = "http://www.idpf.org/2007/opf";
  const dcNamespace = "http://purl.org/dc/elements/1.1/";
  const epubNamespace = "http://www.idpf.org/2007/ops";
  const xhtmlNamespace = "http://www.w3.org/1999/xhtml";
  const ncxNamespace = "http://www.daisy.org/z3986/2005/ncx/";
  const decoder = new TextDecoder("utf-8", {fatal: true});
  const encoder = new TextEncoder();
  const nonTextNavigationElements = new Set(["audio", "canvas", "embed", "iframe", "img", "math", "object", "svg", "video"]);

  function requireValue(condition, message) {
    if (!condition) throw new Error(message);
  }

  function filePath(name) {
    const parts = name.split("/");
    requireValue(!name.match(/[\\\x00-\x1f]/) && parts.every(part => part && part !== "." && part !== ".."),
      "Invalid EPUB resource path");
    return name;
  }

  const crcPolynomial = 0xedb88320 | 0;
  const crcTable = Int32Array.from({length: 256}, (_, byte) => {
    let crc = byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? crcPolynomial : 0);
    return crc;
  });

  function crc32(bytes) {
    let checksum = -1;
    for (const byte of bytes) checksum = (checksum >>> 8) ^ crcTable[(checksum ^ byte) & 255];
    return ~checksum;
  }

  function decompress(bytes, {checksum, size}) {
    // A gzip member uses the same raw DEFLATE payload and CRC as the ZIP entry.
    // The Android 11 stock WebView supports gzip through Compression Streams.
    const header = Uint8Array.of(0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255);
    const trailer = new DataView(new ArrayBuffer(8));
    trailer.setInt32(0, checksum, true);
    trailer.setUint32(4, size, true);
    return new Blob([header, bytes, trailer.buffer]).stream().pipeThrough(new DecompressionStream("gzip"));
  }

  class Archive {
    constructor(buffer) {
      this.bytes = new Uint8Array(buffer);
      this.view = new DataView(buffer);
      const size = this.bytes.length;
      let end = size - 22;
      while (end >= Math.max(0, size - 65557)) {
        if (this.u32(end) === 0x06054b50 && end + 22 + this.u16(end + 20) === size) break;
        end--;
      }
      requireValue(end >= Math.max(0, size - 65557) && this.u16(end + 4) === 0 && this.u16(end + 6) === 0,
        "Invalid EPUB directory");
      const count = this.u16(end + 10);
      this.directoryStart = this.u32(end + 16);
      requireValue(count > 0 && count <= maxEntries && count === this.u16(end + 8) &&
        this.directoryStart + this.u32(end + 12) === end, "Unsupported EPUB archive");
      this.entries = new Map();
      let cursor = this.directoryStart;
      for (let i = 0; i < count; i++) {
        requireValue(cursor + 46 <= end && this.u32(cursor) === 0x02014b50, "Invalid EPUB entry");
        const nameLength = this.u16(cursor + 28);
        const next = cursor + 46 + nameLength + this.u16(cursor + 30) + this.u16(cursor + 32);
        requireValue(next <= end && this.u16(cursor + 34) === 0, "Invalid EPUB directory entry");
        const name = decoder.decode(this.bytes.subarray(cursor + 46, cursor + 46 + nameLength));
        if (!name.endsWith("/")) {
          requireValue(!this.entries.has(filePath(name)), "Duplicate EPUB resource");
          this.entries.set(name, {
            offset: this.u32(cursor + 42),
            packed: this.u32(cursor + 20),
            size: this.u32(cursor + 24),
            checksum: this.view.getInt32(cursor + 16, true),
            method: this.u16(cursor + 10),
            flags: this.u16(cursor + 8),
          });
        }
        cursor = next;
      }
      requireValue(cursor === end, "Invalid EPUB directory size");
    }

    u16(offset) { return this.view.getUint16(offset, true); }
    u32(offset) { return this.view.getUint32(offset, true); }

    async text(name, limit) {
      const entry = this.entries.get(name);
      requireValue(entry && entry.size <= limit && entry.packed <= limit + 65536 && !(entry.flags & 1),
        "Unavailable or oversize EPUB content");
      const {offset, method, flags, packed, size} = entry;
      requireValue(offset + 30 <= this.directoryStart && this.u32(offset) === 0x04034b50 &&
        flags === this.u16(offset + 6) && method === this.u16(offset + 8), "Invalid EPUB resource header");
      const nameEnd = offset + 30 + this.u16(offset + 26);
      const start = nameEnd + this.u16(offset + 28);
      requireValue(start + packed <= this.directoryStart &&
        decoder.decode(this.bytes.subarray(offset + 30, nameEnd)) === name, "Invalid EPUB resource bounds");
      const packedBytes = this.bytes.subarray(start, start + packed);
      let output;
      if (method === 0) {
        requireValue(packed === size, "Invalid EPUB resource length");
        output = packedBytes;
      } else {
        requireValue(method === 8, "Unsupported EPUB compression");
        const stream = decompress(packedBytes, entry);
        const reader = stream.getReader();
        output = new Uint8Array(size);
        let length = 0;
        try {
          for (;;) {
            const {done, value} = await reader.read();
            if (done) break;
            requireValue(length + value.length <= size, "EPUB data exceeds declared size");
            output.set(value, length);
            length += value.length;
          }
        } finally {
          await reader.cancel();
          reader.releaseLock();
        }
        requireValue(length === size, "Truncated EPUB content");
      }
      requireValue(crc32(output) === entry.checksum, "EPUB content checksum failed");
      return decoder.decode(output);
    }
  }

  function xml(source) {
    requireValue(!source.toLowerCase().includes("<!doctype"), "Unsupported EPUB document type");
    const doc = new DOMParser().parseFromString(source, "application/xml");
    requireValue(!doc.getElementsByTagNameNS("*", "parsererror").length, "Invalid EPUB metadata");
    return doc;
  }

  function elements(parent, name, namespace = "*") {
    return [...(parent?.getElementsByTagNameNS(namespace, name) ?? [])];
  }

  function hasToken(attribute, token) {
    return attribute?.trim().split(/\s+/).includes(token) ?? false;
  }

  function resolveReference(base, href) {
    const relative = href?.trim();
    requireValue(relative && !relative.startsWith("/") && !relative.includes("\\") && !/^[a-z][a-z0-9+.-]*:/i.test(relative),
      "Invalid EPUB chapter reference");
    const origin = "https://epub.invalid/";
    const baseUrl = new URL(base.split("/").map(encodeURIComponent).join("/"), origin);
    const address = new URL(relative, baseUrl);
    requireValue(address.origin === baseUrl.origin && !address.search, "External EPUB chapter reference");
    return {path: filePath(decodeURIComponent(address.pathname.slice(1))), fragmented: !!address.hash};
  }

  function metadataLabel(text) {
    if (/[\x00-\x08\x0b-\x0c\x0e-\x1f\x7f-\x9f]/.test(text)) return "";
    const normalized = text.normalize("NFC").trim().replace(/\s+/g, " ");
    return [...normalized].slice(0, maxLabelCharacters).join("").trimEnd();
  }

  function navigationLabel(link) {
    const nodes = link.ownerDocument.createTreeWalker(link,
      NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT | NodeFilter.SHOW_CDATA_SECTION);
    const parts = [];
    for (let node = nodes.nextNode(); node; node = nodes.nextNode()) {
      if (node.nodeType === Node.TEXT_NODE || node.nodeType === Node.CDATA_SECTION_NODE) {
        parts.push(node.nodeValue);
      } else if (nonTextNavigationElements.has(node.localName)) {
        parts.push(node.getAttribute("alt") ?? node.getAttribute("title") ?? "");
      }
    }
    return parts.join("");
  }

  function publicationAuthor(metadata) {
    const rolesById = new Map();
    for (const element of elements(metadata, "meta", opfNamespace)) {
      if (element.getAttribute("property") !== "role") continue;
      const refines = element.getAttribute("refines");
      const role = element.textContent.trim();
      if (!refines?.startsWith("#") || !role) continue;
      const id = refines.slice(1);
      if (!rolesById.has(id)) rolesById.set(id, []);
      rolesById.get(id).push(role);
    }
    const authors = [];
    const plainCreators = [];
    const creators = [...(metadata?.children ?? [])].filter(element => element.namespaceURI === dcNamespace && element.localName === "creator");
    for (const element of creators) {
      const name = metadataLabel(element.textContent);
      if (!name) continue;
      const roles = rolesById.get(element.getAttribute("id")) ?? [];
      const legacy = element.getAttributeNS(opfNamespace, "role")?.trim();
      if (legacy === "aut" || roles.includes("aut")) authors.push(name);
      else if (!legacy && !roles.length) plainCreators.push(name);
    }
    return metadataLabel([...new Set(authors.length ? authors : plainCreators)].join(", "));
  }

  async function chapterTitles(archive, packagePath, item, paths, ncx = false) {
    const titles = new Map();
    if (!item) return titles;
    try {
      const {path: navigationPath} = resolveReference(packagePath, item.getAttribute("href"));
      const source = await archive.text(navigationPath, maxXmlBytes);
      // Discard the conventional declarations here without loading a DTD.
      const declaration = ncx
        ? /<!DOCTYPE\s+ncx\s+PUBLIC\s+["']-\/\/NISO\/\/DTD ncx 2005-1\/\/EN["']\s+["']https?:\/\/www\.daisy\.org\/z3986\/2005\/ncx-2005-1\.dtd["']\s*>/i
        : /<!DOCTYPE\s+html\s*>/i;
      const document = xml(source.replace(declaration, ""));
      const section = ncx ? elements(document, "navMap", ncxNamespace)[0]
        : elements(document, "nav", xhtmlNamespace).find(node => hasToken(node.getAttributeNS(epubNamespace, "type"), "toc"));
      const namespace = ncx ? ncxNamespace : xhtmlNamespace;
      for (const link of elements(section, ncx ? "navPoint" : "a", namespace)) {
        const children = ncx ? [...link.children].filter(node => node.namespaceURI === ncxNamespace) : [];
        const href = ncx ? children.find(node => node.localName === "content")?.getAttribute("src") : link.getAttribute("href");
        const label = ncx ? children.find(node => node.localName === "navLabel")?.textContent : navigationLabel(link);
        const title = metadataLabel(label ?? "");
        if (!title || !href) continue;
        let reference;
        try {
          reference = resolveReference(navigationPath, href);
        } catch {
          continue; // An unusable TOC link does not affect the spine.
        }
        const {path, fragmented} = reference;
        if (!paths.has(path)) continue;
        const target = titles.get(path) ?? {};
        if (!fragmented) target.root = target.root ?? title;
        else if (target.fragment === undefined) target.fragment = title;
        else if (target.fragment !== title) target.fragment = null;
        titles.set(path, target);
      }
    } catch (failure) {
      console.warn("Could not read the EPUB table of contents", failure);
    }
    return titles;
  }

  async function open(file) {
    requireValue(file.size <= maxArchiveBytes, "EPUB archive exceeds 32 MiB");
    const archive = new Archive(await file.arrayBuffer());
    const mime = archive.entries.get("mimetype");
    requireValue(mime?.offset === 0 && mime.method === 0, "Invalid EPUB content type header");
    requireValue(await archive.text("mimetype", 64) === "application/epub+zip", "Invalid EPUB content type");
    const container = xml(await archive.text("META-INF/container.xml", maxXmlBytes));
    const locator = elements(container, "rootfile").find(node =>
      node.getAttribute("media-type") === "application/oebps-package+xml");
    requireValue(locator?.hasAttribute("full-path"), "Missing EPUB package");
    const packagePath = filePath(locator.getAttribute("full-path"));
    const packageDoc = xml(await archive.text(packagePath, maxXmlBytes));
    const manifest = elements(packageDoc, "manifest")[0];
    const spine = elements(packageDoc, "spine")[0];
    requireValue(manifest && spine, "Missing EPUB reading order");
    const items = elements(manifest, "item");
    const itemById = new Map(items.map(item => [item.getAttribute("id"), item]));
    const chapters = [];
    for (const occurrence of elements(spine, "itemref")) {
      const item = itemById.get(occurrence.getAttribute("idref"));
      if (!item || occurrence.getAttribute("linear") === "no" ||
          item.getAttribute("media-type") !== "application/xhtml+xml" ||
          hasToken(item.getAttribute("properties"), "nav")) continue;
      const {path} = resolveReference(packagePath, item.getAttribute("href"));
      const resource = archive.entries.get(path);
      if (!resource || resource.size > maxChapterBytes || (resource.flags & 1) ||
          encoder.encode(path).length > maxChapterPathBytes || /[\x7f-\x9f]/.test(path)) continue;
      const label = path.slice(path.lastIndexOf("/") + 1).replace(/\.(xhtml|html|htm)$/i, "");
      chapters.push({path, label});
    }
    requireValue(chapters.length > 0 && chapters.length <= 512, "No supported EPUB chapters");
    const paths = new Set(chapters.map(chapter => chapter.path));
    const navigation = items.find(item => item.getAttribute("media-type") === "application/xhtml+xml" &&
      hasToken(item.getAttribute("properties"), "nav"));
    const titles = await chapterTitles(archive, packagePath, navigation, paths);
    const ncx = itemById.get(spine.getAttribute("toc"));
    const missingPaths = new Set([...paths].filter(path => !titles.has(path)));
    if (missingPaths.size && ncx?.getAttribute("media-type") === "application/x-dtbncx+xml") {
      for (const [path, title] of await chapterTitles(archive, packagePath, ncx, missingPaths, true)) {
        titles.set(path, title);
      }
    }
    for (const chapter of chapters) {
      const title = titles.get(chapter.path);
      const publishedTitle = title?.root ?? title?.fragment;
      if (publishedTitle) {
        chapter.publishedTitle = publishedTitle;
        chapter.label = publishedTitle;
      }
    }
    const metadata = elements(packageDoc, "metadata")[0];
    const bookTitle = elements(metadata, "title")[0]?.textContent.trim() ?? "";
    return {
      chapters,
      title: bookTitle,
      author: publicationAuthor(metadata),
      chapter: async index => {
        requireValue(Number.isInteger(index) && index >= 0 && index < chapters.length, "Unknown EPUB chapter");
        return archive.text(chapters[index].path, maxChapterBytes);
      },
    };
  }

  globalThis.typologueEpub = Object.freeze({open, maxArchiveBytes});
})();
