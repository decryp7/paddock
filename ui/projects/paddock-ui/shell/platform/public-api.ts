/**
 * `@decryp7/paddock-ui/shell/platform`: which operating system this window runs on (`currentOs`, `currentPlatform`). A light entry:
 * pure functions, no Angular, no messages, no other shell entry. `shell/menu` re-exports it.
 */
export { currentOs, currentPlatform, type KeyPlatform, type MenuOs } from './src/platform';
