import { gitState, type GitState } from '@shared/work'
import { HStack } from '../../components/Stack'
import { Text } from '../../components/Text'
import { useTr } from '../../lib/use-language'

const LINE: Record<GitState, string> = {
  repo: 'Git repository',
  none: 'Not a git repository',
  missing: "Git isn't installed on this computer",
}

/** Under a bot's folder in its settings: whether it is a git repository. */
export function GitStateLine({ bot }: { bot: { gitRepo: boolean; gitInstalled: boolean } }) {
  const tr = useTr()
  return (
    <HStack gap={4}>
      <Text size="caption" tone="secondary">{tr(LINE[gitState(bot)])}</Text>
    </HStack>
  )
}
