import { Button, IconButton, SegmentedChoice } from '../../components/Controls'
import { Icon } from '../../components/Icon'
import { Text } from '../../components/Text'
import { accessPages, accessPageReady } from '../../lib/access-onboarding'
import { useTr } from '../../lib/use-language'
import { useScreenViewed } from '../../store/analytics'
import { AccessNotice, DeviceAccessNotice } from './ComputerAccessView'
import { AccessSteps } from './AccessSteps'
import { useAccessPage } from './use-access-page'
import { useComputerAccess } from './use-computer-access'
import appIcon from '../../../../resources/icon.png'
import './access-onboarding.css'

/** `onBack`: back to the way of signing in, from the first page. */
export function AccessOnboarding({ onContinue, onBack }: { onContinue: (ready: boolean) => void; onBack?: () => void }) {
  const access = useComputerAccess()
  const tr = useTr()
  const pages = accessPages(window.codync.platform)
  const { selection, setSelection, clear } = useAccessPage(pages.map((page) => page.id), access.step, access.screen)
  const index = pages.findIndex((page) => page.id === selection)
  const isLast = index === pages.length - 1
  const ready = access.step === 'ready'
  useScreenViewed('computer_access')

  const finish = () => {
    clear()
    onContinue(ready)
  }
  const back = index > 0 ? () => setSelection(pages[index - 1]!.id) : onBack && (() => {
    clear()
    onBack()
  })

  // Until the first check, a device-role Mac would read as one waiting for its host: show nothing yet.
  if (!access.checked) return <section className="computer-access access-onboarding" aria-label={tr('Computer access setup')} aria-busy />
  return <section className="computer-access access-onboarding" aria-label={tr('Computer access setup')}>
    <div className="access-onboarding-content">
      <header className="access-onboarding-header">
        <img src={appIcon} width={80} height={80} alt="Nimbus" draggable={false} />
        <Text as="div" size="body" tone="secondary">{tr('Computer access')}</Text>
        <Text as="div" size="caption" tone="secondary">{access.computerName}</Text>
      </header>
      {access.device ? <div className="access-onboarding-device"><DeviceAccessNotice access={access} /></div> : <>
      <div className="access-onboarding-picker" role="group" aria-label={tr('Computer access setup')}>
        <SegmentedChoice selection={selection} options={pages} onChange={setSelection} />
      </div>
      <div className="access-onboarding-stage">
        {pages.map((page, i) => <div key={page.id}
          className={`access-onboarding-panel ${selection === page.id ? 'selected' : i < index ? 'before' : 'after'}`}
          inert={selection !== page.id} aria-hidden={selection !== page.id}>
          <AccessSteps access={access} selection={page.id} />
          {access.step === 'host' ? <AccessNotice title="Waiting for your computer" icon="desktopcomputer">Start or restart the host from Codync’s menu to continue. We’ll check again automatically.</AccessNotice> : null}
          {access.step === 'unavailable' ? <AccessNotice title="Computer access is unavailable" icon="desktopcomputer.trianglebadge.exclamationmark">Install the full Codync desktop app to finish setup.</AccessNotice> : null}
          {access.error ? <AccessNotice title="Couldn’t finish setup" icon="exclamationmark.circle" error>{access.error}</AccessNotice> : null}
          {['capture', 'input', 'portal'].includes(page.id) && ['enable', 'helper'].includes(access.step)
            ? <div className="access-onboarding-prerequisite"><Button kind="secondary" onClick={() => window.codync.platform === 'darwin' ? void access.enable() : setSelection('helper')}>{tr('Enable remote screen')}</Button></div> : null}
        </div>)}
      </div>
      </>}
      <footer className="access-onboarding-footer">
        <Text size="caption" tone="secondary" tabular>{access.device ? '' : `${index + 1} / ${pages.length}`}</Text>
        <div className="access-onboarding-navigation">
          {back && !access.device ? <IconButton title="Back" icon="chevron.left" onClick={back} /> : null}
          <IconButton title="Check again" icon="arrow.clockwise" onClick={() => void access.refresh()} />
          {access.device ? <Button kind="secondary" onClick={finish}>{tr(ready ? 'Get started' : 'Set up later')}<Icon name="arrow.right" size={12} /></Button>
            : <Button kind="secondary" onClick={() => isLast ? finish() : setSelection(pages[index + 1]!.id)}>
            {tr(isLast ? (accessPageReady(selection, access.step, access.screen) ? 'Get started' : 'Set up later') : accessPageReady(selection, access.step, access.screen) ? 'Continue' : 'Set up later')}<Icon name="arrow.right" size={12} />
          </Button>}
        </div>
      </footer>
      <p className="access-onboarding-note">{tr('Permissions stay on this computer. You can change them later in Settings → Computer access.')}</p>
    </div>
  </section>
}
