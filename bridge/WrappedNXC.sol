// SPDX-License-Identifier: GPL-3.0-or-later
pragma solidity 0.8.39;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";

/// Копия NXC для Ethereum (docs/BRIDGE.md). Хозяина у контракта нет.
/// Выпуск — только по подписям `threshold` хранителей под номером настоящего перевода в цепи Cynix;
/// каждый номер — один раз. Возврат — `burn`: копия сжигается, мост отдаёт NXC.
/// `cap` и `dailyLimit` ограничивают ущерб, если ключи хранителей украдут.
contract WrappedNXC is ERC20, EIP712 {
    bytes32 private constant MINT = keccak256("Mint(bytes32 depositId,address to,uint64 amount)");
    bytes32 private constant UNPAUSE = keccak256("Unpause(uint256 round)");

    uint256 public immutable threshold;
    uint256 public immutable cap;
    uint256 public immutable dailyLimit;
    uint64 public immutable minBurn;
    address[] public signers;
    mapping(address => bool) public isSigner;
    mapping(bytes32 => bool) public minted;
    mapping(uint256 => uint256) public mintedOnDay;
    uint256 public burns;
    bool public paused;
    uint256 public pauseRound;

    event Minted(bytes32 indexed depositId, address indexed to, uint64 amount);
    /// `nxcKey` — 32 байта адреса Cynix, куда мост отдаст монеты.
    event Burned(uint256 indexed id, address indexed from, bytes32 nxcKey, uint64 amount);
    event Paused(address by);
    event Unpaused();

    error BadConfig();
    error BadSignatures();
    error AlreadyMinted();
    error OverCap();
    error OverDailyLimit();
    error MintingPaused();
    error NotSigner();
    error BadBurn();

    constructor(address[] memory signers_, uint256 threshold_, uint256 cap_, uint256 dailyLimit_, uint64 minBurn_)
        ERC20("Wrapped Cynix (testnet)", "wNXC")
        EIP712("Wrapped NXC", "1")
    {
        if (threshold_ == 0 || threshold_ > signers_.length || cap_ == 0 || dailyLimit_ == 0 || minBurn_ == 0) revert BadConfig();
        for (uint256 i; i < signers_.length; i++) {
            if (signers_[i] == address(0) || isSigner[signers_[i]]) revert BadConfig();
            isSigner[signers_[i]] = true;
        }
        signers = signers_;
        (threshold, cap, dailyLimit, minBurn) = (threshold_, cap_, dailyLimit_, minBurn_);
    }

    /// Как у NXC: 8 знаков после точки.
    function decimals() public pure override returns (uint8) {
        return 8;
    }

    function signerCount() external view returns (uint256) {
        return signers.length;
    }

    /// Выпустить копию. Вызвать может кто угодно: получатель и сумма — внутри подписей.
    function mint(bytes32 depositId, address to, uint64 amount, bytes[] calldata sigs) external {
        if (paused) revert MintingPaused();
        if (minted[depositId]) revert AlreadyMinted();
        _check(keccak256(abi.encode(MINT, depositId, to, amount)), sigs);
        uint256 day = block.timestamp / 1 days;
        mintedOnDay[day] += amount;
        if (mintedOnDay[day] > dailyLimit) revert OverDailyLimit();
        if (totalSupply() + amount > cap) revert OverCap();
        minted[depositId] = true;
        _mint(to, amount);
        emit Minted(depositId, to, amount);
    }

    /// Вернуть: сжечь копию и получить NXC. Работает и на паузе — выход закрыть нельзя.
    function burn(uint64 amount, bytes32 nxcKey) external {
        if (amount < minBurn || nxcKey == 0) revert BadBurn();
        _burn(msg.sender, amount);
        emit Burned(burns++, msg.sender, nxcKey, amount);
    }

    /// Остановить выпуск может любой один хранитель, продолжить — только `threshold` вместе.
    function pause() external {
        if (!isSigner[msg.sender]) revert NotSigner();
        paused = true;
        emit Paused(msg.sender);
    }

    function unpause(bytes[] calldata sigs) external {
        _check(keccak256(abi.encode(UNPAUSE, pauseRound)), sigs);
        pauseRound++;
        paused = false;
        emit Unpaused();
    }

    /// Ровно `threshold` подписей разных хранителей, по возрастанию адреса (так повтор невозможен).
    function _check(bytes32 structHash, bytes[] calldata sigs) private view {
        if (sigs.length != threshold) revert BadSignatures();
        bytes32 digest = _hashTypedDataV4(structHash);
        address last;
        for (uint256 i; i < sigs.length; i++) {
            (address who, ECDSA.RecoverError err,) = ECDSA.tryRecover(digest, sigs[i]);
            if (err != ECDSA.RecoverError.NoError || who <= last || !isSigner[who]) revert BadSignatures();
            last = who;
        }
    }
}
