const logo = new URL('./assets/logo.png', import.meta.url).href

export function Brand({ small, toggle }: { small: boolean; toggle: () => void }) {
  return (
    <button
      className="brand"
      title="折叠或展开导航"
      aria-expanded={!small}
      aria-label={small ? '超级小账套，展开导航' : '超级小账套，折叠导航'}
      onClick={toggle}
    >
      <img src={logo} width="36" height="36" alt="" />
      {!small && '超级小账套'}
    </button>
  )
}
