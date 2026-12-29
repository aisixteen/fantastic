# The copy of a test's yaml that the container holds (in-container.sh): the same document with no
# whole comment line, and with the test's `id` as its `title`, so that a model under test does not
# read there what is checked.
#
#   awk -f in-container.awk <file> <file>      (the file twice: the id is read first)
#
# A line with `#` inside a block text (`script: |`) is that text's own and stays, and so does a
# comment behind a value.

function indent(s) {
    match(s, /^ */)
    return RLENGTH
}

# the first reading: the id
FNR == NR {
    if ($0 ~ /^id:[ \t]/) {
        id = $0
        sub(/^id:[ \t]+/, "", id)
        sub(/[ \t]+#.*$/, "", id)
    }
    next
}

# a block text: every line as deep as its first one, and the empty lines between them
block {
    if ($0 ~ /^[ \t]*$/) {
        print
        next
    }
    if (!deep && indent($0) > owner) deep = indent($0)
    if (deep && indent($0) >= deep) {
        print
        next
    }
    block = 0
}

# the title, and the lines a long one goes on in
title {
    if ($0 ~ /^[ \t]/ || $0 == "") next
    title = 0
}
/^title:/ {
    print "title: " id
    title = 1
    next
}

/^[ \t]*#/ { next }

{ print }

# `key: |` or `- >-`: a block text starts on the next line. With a depth of its own (`|2`) its
# first line may be the deeper one, so any deeper line belongs to it.
/(^|[-:])[ \t]+[|>][-+0-9]*([ \t]+#.*)?[ \t]*$/ {
    block = 1
    owner = indent($0)
    deep = ($0 ~ /[|>][-+]?[1-9][-+]?([ \t]+#.*)?[ \t]*$/) ? owner + 1 : 0
}
