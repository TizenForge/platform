# /// script
# requires-python = ">=3.11"
# dependencies = ["dnfile>=0.15"]
# ///
"""Print the P/Invoke declarations of .NET assemblies: library, C name, managed name and decoded signature.

Use it for a TV library without a public header: copy the assemblies from /usr/share/dotnet.tizen/framework of the TV,
and run `uv run --script xtask/headers/pinvoke.py <file>.dll...`. The `.ni.dll` native images have no metadata.
"""

import sys

import dnfile

PRIMITIVES = {
    0x01: "void", 0x02: "bool", 0x03: "char16", 0x04: "i8", 0x05: "u8", 0x06: "i16", 0x07: "u16",
    0x08: "i32", 0x09: "u32", 0x0A: "i64", 0x0B: "u64", 0x0C: "f32", 0x0D: "f64", 0x0E: "string",
    0x18: "isize", 0x19: "usize", 0x1C: "object",
}


class Reader:
    def __init__(self, data, pe):
        self.data, self.pos, self.pe = data, 0, pe

    def byte(self):
        value = self.data[self.pos]
        self.pos += 1
        return value

    def compressed(self):
        first = self.byte()
        if first & 0x80 == 0:
            return first
        if first & 0xC0 == 0x80:
            return ((first & 0x3F) << 8) | self.byte()
        return ((first & 0x1F) << 24) | (self.byte() << 16) | (self.byte() << 8) | self.byte()

    def type_name(self, coded):
        table, index = coded & 3, coded >> 2
        tables = self.pe.net.mdtables
        try:
            if table == 0:
                row = tables.TypeDef.rows[index - 1]
            elif table == 1:
                row = tables.TypeRef.rows[index - 1]
            else:
                return f"spec{index}"
            return f"{row.TypeNamespace}.{row.TypeName}".lstrip(".")
        except (AttributeError, IndexError):
            return f"type{coded}"

    def type(self):
        code = self.byte()
        if code in PRIMITIVES:
            return PRIMITIVES[code]
        if code == 0x0F:
            return "*" + self.type()
        if code == 0x10:
            return "ref " + self.type()
        if code in (0x11, 0x12):
            kind = "enum/struct" if code == 0x11 else "class"
            name = self.type_name(self.compressed())
            return self.resolve_enum(name) if kind == "enum/struct" else name
        if code == 0x1D:
            return "[" + self.type() + "]"
        if code == 0x1B:
            return "fnptr(" + ", ".join(self.method()[1]) + ")"
        if code in (0x1F, 0x20):
            self.compressed()
            return self.type()
        if code == 0x15:
            base = self.type()
            count = self.compressed()
            return base + "<" + ", ".join(self.type() for _ in range(count)) + ">"
        return f"?{code:#x}"

    def resolve_enum(self, name):
        # Show the underlying type of an enum of this assembly, which is what C sees.
        for row in self.pe.net.mdtables.TypeDef.rows if self.pe.net.mdtables.TypeDef else []:
            if f"{row.TypeNamespace}.{row.TypeName}".lstrip(".") == name:
                extends = row.Extends.row
                if extends is not None and getattr(extends, "TypeName", "") == "Enum":
                    return f"{name}(enum)"
        return name

    def method(self):
        flags = self.byte()
        if flags & 0x10:
            self.compressed()
        count = self.compressed()
        result = self.type()
        return result, [self.type() for _ in range(count)]


def main(paths):
    for path in paths:
        pe = dnfile.dnPE(path)
        tables = pe.net.mdtables if pe.net else None
        if tables is None or tables.ImplMap is None:
            continue
        for row in tables.ImplMap.rows:
            method = row.MemberForwarded.row
            library = row.ImportScope.row.Name
            raw = method.Signature.value if hasattr(method.Signature, "value") else method.Signature
            try:
                result, params = Reader(bytes(raw), pe).method()
                signature = f"({', '.join(params)}) -> {result}"
            except (IndexError, TypeError) as error:
                signature = f"<undecoded: {error}>"
            print(f"{path.rsplit('/', 1)[-1]}\t{library}\t{row.ImportName}\t{method.Name}\t{signature}")


if __name__ == "__main__":
    main(sys.argv[1:])
