# Tab completion of ./dev for zsh, printed by `./dev completion zsh`. The tool that `./dev hooks install` put into the repository answers:
# it is there already, so that Tab never builds one. A line of its answer is a word, a tab and what the word means; a line without a tab
# is for the person.
_paddock_dev() {
  local common tool answer line dev=${~${(Q)words[1]}}
  local -a values shown
  if ! common=$(git -C "${dev:h}" rev-parse --path-format=absolute --git-common-dir 2>&1); then
    _message -r "${common%%$'\n'*}"
    return 1
  fi
  tool=$common/paddock/hooks/paddock-dev
  if [[ ! -x $tool ]]; then
    _message -r "Tab asks the tool that ./dev hooks install puts into the repository, and none is there yet."
    return 1
  fi
  values=("${(@)words[2,CURRENT-1]}")
  (( CURRENT > 2 )) || values=()
  if ! answer=$("$tool" completion answer -- "${(@Q)values}" "${(Q)PREFIX}" 2>&1); then
    _message -r "${answer%%$'\n'*} An older tool is renewed by ./dev hooks install."
    return 1
  fi
  values=()
  for line in "${(@f)answer}"; do
    if [[ $line == *$'\t'* ]]; then
      values+=("${line%%$'\t'*}")
      line=${line/$'\t'/  }
      shown+=("${line[1,COLUMNS-1]}")
    elif [[ -n $line ]]; then
      _message -r "$line"
    fi
  done
  if (( $#values )); then
    compadd -l -V dev -d shown -a values
  elif [[ -z $answer ]]; then
    _files
  fi
}
if (( $+functions[compdef] )); then
  compdef _paddock_dev dev
else
  print -u2 "dev: zsh completes nothing yet. Run first: autoload -Uz compinit && compinit"
fi
