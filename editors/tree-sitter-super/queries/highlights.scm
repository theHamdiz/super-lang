; Where two patterns match the same token, the later one counts: the general ones come first.

; --- names, operators and delimiters ----------------------------------------
(ident) @variable
(operator) @operator
((operator) @operator.ternary
  (#eq? @operator.ternary "?"))
(punctuation) @punctuation.delimiter
":" @punctuation.delimiter

; --- label: value  (property before colon) ----------------------------------
;   host: "localhost"   {http: 80}   id: i64
(
  (ident) @property
  .
  ":"
)

; --- comments ---------------------------------------------------------------
(doc_comment) @comment.documentation
(inner_doc_comment) @comment.documentation
(doc_block) @comment.documentation
(inner_doc_block) @comment.documentation
(comment) @comment

; Executable //# / /*# … #*/ — distinct from inert comments
(meta_comment) @attribute
(meta_comment) @keyword

; Hygienic quote / splice staging
(quote_expr) @punctuation.special
(splice_expr) @punctuation.special
(comptime_binding) @constant.macro
(goal_type) @function.builtin

; --- literals / values ------------------------------------------------------
(raw_string) @string.special
(string) @string
(string_content) @string
(escape_sequence) @string.escape
(invalid_escape) @string.escape.invalid
(interpolation) @embedded

(number) @number

; true / false / none / it / index are keyword tokens — restyle by text
((keyword) @boolean
  (#match? @boolean "^(true|false)$"))

((keyword) @constant.builtin
  (#eq? @constant.builtin "none"))

((keyword) @variable.special
  (#match? @variable.special "^(it|index)$"))

((keyword) @type
  (#match? @type "^(type|Code)$"))

((keyword) @keyword
  (#match? @keyword "^(use|as|test|state|when|select|ensure|else|for|each|while|loop|break|continue|in|return|fail|panic|or|err|if|await|scope|spawn|parallel|par|chan|shared|after|trait|embed|where)$"))

; Soft keywords after `.` win over the import/control keyword capture above
; (`@app.use` / `app.use` are methods, not `use` directives).
(
  (punctuation) @_dot
  (#eq? @_dot ".")
  .
  (keyword) @function.method
)

((keyword) @keyword.function
  (#match? @keyword.function "^par$"))

; `get "/path"` and the other lines of a `#routes { … }` table
(
  ((ident) @function.special
    (#match? @function.special "^(get|post|put|patch|delete|head|options|any)$"))
  .
  (string)
)

; Attributes in front of a declaration: `#get("/path")`, `#law("…")`, `#cfg(…)`; claims in a loop: `#invariant(…)`
((comptime_binding) @attribute
  (#match? @attribute "^#(get|post|put|patch|delete|head|options|any|law|proof|requires|ensures|cfg|inline|simd|unroll|symmetric|memory|uses|never_panics|invariant|decreases)$"))

; `Shape: Display, Eq = {` names traits after the colon
(
  (ident) @type
  .
  ":"
  .
  (core_trait) @type.builtin
  (#match? @type "^[A-Z]")
)

; --- types ------------------------------------------------------------------
(builtin_type) @type.builtin
(core_trait) @type.builtin

((ident) @type
  (#match? @type "^[A-Z][A-Za-z0-9_]*$"))

; ALL_CAPS after PascalCase, so that HTTP-style names are constants
((ident) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]+$"))

; `Timeout = duration where it > 0.s`
(
  ((ident) @type.builtin
    (#eq? @type.builtin "duration"))
  .
  ((keyword) @keyword
    (#eq? @keyword "where"))
)

; `User: Loud = extend {`; elsewhere `extend` is a name
(
  ((operator) @operator
    (#eq? @operator "="))
  .
  ((ident) @keyword
    (#eq? @keyword "extend"))
  .
  "{"
)

; Typed field after colon
(
  ":"
  .
  [
    (builtin_type)
    (core_trait)
  ] @type.builtin
)

(
  ":"
  .
  (ident) @type
  (#match? @type "^[A-Z][A-Za-z0-9_]*$")
)

; --- visibility / mutation --------------------------------------------------
(export_marker) @keyword
(private_marker) @attribute
(mut_marker) @operator

; --- brackets = visual scope (works with Zed colorize_brackets) -------------
[
  "{"
  "}"
  "["
  "]"
  "("
  ")"
] @punctuation.bracket
