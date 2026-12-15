import type { ReactNode } from 'react'
import { Button, CardForm, CardSection, IconButton } from '../../components/Controls'
import { Icon } from '../../components/Icon'
import { Text } from '../../components/Text'
import { useTr } from '../../lib/use-language'
import { useScreenViewed } from '../../store/analytics'
import type { ComputerAccess } from '../../store/computer-access'
import { useComputerAccess } from './use-computer-access'
import { AccessSteps } from './AccessSteps'
import './computer-access.css'

/** Under Settings' title or the setup sheet's (`onContinue`), in their card form. Permission requests remain explicit and local. */
export function ComputerAccessView({ onContinue }: { onContinue?: (ready: boolean) => void }) {
  const access = useComputerAccess()
  const tr = useTr()
  useScreenViewed('computer_access')
  const { screen, step } = access
  const mac = window.codync.platform === 'darwin'
  const windows = window.codync.platform === 'win32'
  const ready = step === 'ready'
  const helperReady = screen?.enabled === true && screen.connected
  const completed = windows ? Number(ready) : (mac
    ? Number(screen?.capture === true) + Number(screen?.input === true)
    : Number(helperReady) + Number(screen?.capture === true && screen.input))
  return (
    <section className="computer-access" aria-label={tr('Computer access setup')}>
      <CardForm>
        {access.checked ? <><header className="computer-access-header">
          <p className="computer-access-lead">{tr(windows ? 'Let a bot work in your apps. You choose which bots can use this computer.' : 'Work in your apps with a bot, or access your screen from your phone. You choose which bots can use this computer.')}</p>
          <DeviceAccessNotice access={access} />
          {step === 'host' ? <AccessNotice title="Waiting for your computer" icon="desktopcomputer">
            Start or restart the host from Codync’s menu to continue. We’ll check again automatically.
          </AccessNotice> : null}
          {step === 'unavailable' ? <AccessNotice title="Computer access is unavailable" icon="desktopcomputer.trianglebadge.exclamationmark">
            Install the full Codync desktop app to finish setup.
          </AccessNotice> : null}
          {access.error ? <AccessNotice title="Couldn’t finish setup" icon="exclamationmark.circle" error>{access.error}</AccessNotice> : null}
        </header>
        {access.device ? null : <CardSection
          title={windows ? 'Availability' : 'Permissions'}
          accessory={<>
            <Text size="caption" tone="secondary" tabular>{ready ? tr('All set') : tr('{done} of {total} ready').replace('{done}', String(completed)).replace('{total}', String(windows ? 1 : 2))}</Text>
            <IconButton title="Check again" icon="arrow.clockwise" size={22} onClick={() => void access.refresh()} />
          </>}
          footer={<>
            <p>{tr(onContinue ? 'Permissions stay on this computer. You can change them later in Settings → Computer access.' : 'Permissions stay on this computer. Your other computers keep their own permissions.')}</p>
            <p>{tr('On iPhone, connect with a QR code or Ask Access. No SSH setup needed.')}</p>
          </>}
        >
          <div className="computer-access-steps"><AccessSteps access={access} /></div>
        </CardSection>}</> : null}
        {onContinue ? <footer className="computer-access-footer">
          <Button kind={ready ? 'primary' : 'secondary'} onClick={() => onContinue(ready)}>{tr(ready ? 'Continue' : 'Set up later')}{ready ? <Icon name="arrow.right" size={12} /> : null}</Button>
        </footer> : null}
      </CardForm>
    </section>
  )
}

export function AccessNotice({ title, icon, error = false, children }: { title: string; icon: string; error?: boolean; children: ReactNode }) {
  const tr = useTr()
  return <div className={`computer-access-notice ${error ? 'error' : ''}`} role={error ? 'alert' : 'status'}>
    <Icon name={icon} size={16} /><div><strong>{tr(title)}</strong><p>{typeof children === 'string' ? tr(children) : children}</p></div>
  </div>
}

/** A device-role Mac (no local host): the state `device-node` reports, with System Settings one click away for the
 *  person to change. Opening Settings requests and grants nothing. */
export function DeviceAccessNotice({ access }: { access: ComputerAccess }) {
  const tr = useTr()
  const { device } = access
  if (!device) return null
  if (device.ready) return <AccessNotice title="Ready for servers" icon="checkmark.circle">Servers you allowed can use this Mac.</AccessNotice>
  return <>
    <AccessNotice title="Not ready for servers" icon="desktopcomputer.trianglebadge.exclamationmark">{device.reason ?? ''}</AccessNotice>
    <div className="computer-access-actions">
      <Button kind="secondary" onClick={() => access.openSettings('capture')}>{tr('Open System Settings')} <Icon name="arrow.up.right.square" size={10} /></Button>
    </div>
  </>
}
