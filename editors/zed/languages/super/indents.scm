"{" @indent
"}" @outdent
"[" @indent
"]" @outdent
"(" @indent
")" @outdent

([
  (keyword) @indent
  (#match? @indent "^(loop|par|when|select|for|each|while|test)$")
]
  .
  "{")
